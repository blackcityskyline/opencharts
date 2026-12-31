//! `BrokerAdapter`: everything a trading platform must answer, and a paper
//! implementation of it (docs/ROADMAP.md → 36.1).
//!
//! The trait is deliberately small and synchronous: accounts, balance,
//! positions, orders, place/modify/cancel/close, ticks in and events out. A real
//! adapter owns its I/O (HTTP, websocket, token refresh); the server wraps it
//! and persists what this crate computes. `PaperBroker` fills against the same
//! tick the chart shows, so the trading UI and the trade manager can be built
//! before any platform account exists.
//!
//! Scope: execution and bookkeeping of lots. Realised PnL, margin and equity
//! stay at the starting balance — the trade journal and the account metrics of
//! a real platform are the source of truth for money.

use std::collections::HashMap;

use chrono::{Datelike, Duration, NaiveDate, TimeZone, Timelike, Utc, Weekday};
use serde::{Deserialize, Serialize};

use crate::journal::{FillKind, SwapProfile, SymbolSpec, TripleDay};

pub type AccountId = String;
pub type PositionId = String;
pub type OrderId = String;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Buy,
    Sell,
}

impl Side {
    pub fn opposite(self) -> Side {
        match self {
            Side::Buy => Side::Sell,
            Side::Sell => Side::Buy,
        }
    }

    /// The price a position of this side closes at: a long sells the bid.
    fn close_price(self, bid: f64, ask: f64) -> f64 {
        match self {
            Side::Buy => bid,
            Side::Sell => ask,
        }
    }
}

/// One pip of a five-digit FX pair. A symbol with a coarser tick (JPY, metals,
/// indices) uses `0.01`; `PaperBroker::pip_of` decides per symbol.
pub const PIP: f64 = 1e-4;

/// The canonical spelling of a symbol's pair: no venue prefix, no separator.
pub fn canonical_pair(symbol: &str) -> String {
    crate::costs::canonical_symbol(symbol)
}

/// The venue cap for `clientOrderId` on cTrader.
pub const BROKER_KEY_MAX: usize = 50;

/// A venue-safe idempotency key: keys within `BROKER_KEY_MAX` and outside the
/// reserved `v1:` namespace pass through; longer keys and keys already in that
/// namespace fold to a stable `v1:<32 hex sha256>` value, so a short key that
/// spells another key's hash cannot collide with it. The original key stays in
/// the server's ledger and events.
pub fn broker_key(key: &str) -> String {
    if key.len() <= BROKER_KEY_MAX && !key.starts_with("v1:") {
        return key.to_owned();
    }
    let digest = crate::experiments::sha256_hex(key.as_bytes());
    format!("v1:{}", &digest[..32])
}

/// What one fill costs (docs/ROADMAP.md → 52.3). `spread` is `fixed` (the pips
/// below) or `archive` (the spread of the bar being filled against); the spread
/// is charged half on each side of the mid, so a round trip pays it once.
///
/// `swap` is the account's report switch; `swapLong` and `swapShort` are the
/// per-lot overnight cost for each side (negative credits), charged when a
/// position is closed for every night it was held (56.6).
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct CostModel {
    pub spread: String,
    pub spread_pips: f64,
    pub commission_per_lot: f64,
    pub swap: bool,
    /// Cost per lot per night for a long, negative when it credits.
    pub swap_long: f64,
    /// Cost per lot per night for a short, negative when it credits.
    pub swap_short: f64,
    pub slippage_pips: f64,
}

impl Default for CostModel {
    fn default() -> Self {
        Self {
            spread: "fixed".to_owned(),
            spread_pips: 0.0,
            commission_per_lot: 0.0,
            swap: true,
            swap_long: 0.0,
            swap_short: 0.0,
            slippage_pips: 0.0,
        }
    }
}

impl CostModel {
    pub fn check(&self) -> Result<(), String> {
        if self.spread != "fixed" && self.spread != "archive" {
            return Err(format!(
                "`costModel.spread` must be fixed or archive, not {:?}",
                self.spread
            ));
        }
        for (name, value) in [
            ("spreadPips", self.spread_pips),
            ("commissionPerLot", self.commission_per_lot),
            ("slippagePips", self.slippage_pips),
        ] {
            if !value.is_finite() || value < 0.0 {
                return Err(format!("`costModel.{name}` must be zero or positive"));
            }
        }
        // A swap rate is a rate, not a cost: a negative one credits the account,
        // and a broker's `swapShort` often does.
        for (name, value) in [("swapLong", self.swap_long), ("swapShort", self.swap_short)] {
            if !value.is_finite() {
                return Err(format!("`costModel.{name}` must be finite"));
            }
        }
        Ok(())
    }

    /// What this many lots cost in commission, on one deal.
    fn commission(&self, lots: f64) -> f64 {
        self.commission_per_lot * lots
    }

    /// The half spread a side pays around the mid, in `pip` units.
    fn half_spread(&self, pip: f64) -> f64 {
        self.spread_pips * pip / 2.0
    }

    /// Overnight financing for `lots` of `side` held from `opened_at` to `now`,
    /// charged per rollover of the symbol's own profile (56.15) and never for
    /// a trade held inside one day. A partial close pays its share.
    fn swap(&self, profile: SwapProfile, side: Side, opened_at: i64, now: i64, lots: f64) -> f64 {
        // The model's own switch: a false here charges no overnight at all,
        // whatever the account's rates (70.3). The flag used to be ignored.
        if !self.swap {
            return 0.0;
        }
        let rate = match side {
            Side::Buy => self.swap_long,
            Side::Sell => self.swap_short,
        };
        rate * lots * rollover_nights(profile, opened_at, now)
    }

    /// A price moved against the order: a buy pays more, a sell receives less.
    fn slip(&self, side: Side, price: f64, pip: f64) -> f64 {
        let slip = self.slippage_pips * pip;
        match side {
            Side::Buy => price + slip,
            Side::Sell => price - slip,
        }
    }
}

/// The code a close reports when its symbol carried no swap profile and was
/// charged the forex default (56.15). Named, never silent.
pub const SWAP_PROFILE_DEFAULT: &str = "swap_profile_default";

/// Nights of financing between two instants: one per rollover the symbol's
/// anchor crosses, three on the profile's triple day because the weekend
/// settles with it, and — unless the profile charges them — none on Saturday
/// or Sunday. A position held inside one day crosses none, whatever its hours.
fn rollover_nights(profile: SwapProfile, opened_at: i64, now: i64) -> f64 {
    if now <= opened_at {
        return 0.0;
    }
    let (Some(opened), Some(closed)) = (
        Utc.timestamp_opt(opened_at, 0).single(),
        Utc.timestamp_opt(now, 0).single(),
    ) else {
        return 0.0;
    };
    let tz = profile.rollover_anchor.timezone();
    let mut date = opened.with_timezone(&tz).date_naive();
    let last = closed.with_timezone(&tz).date_naive();
    let mut nights = 0.0;
    while date <= last {
        let weekend = matches!(date.weekday(), Weekday::Sat | Weekday::Sun);
        let triple = match profile.triple_day {
            TripleDay::Wednesday => date.weekday() == Weekday::Wed,
            TripleDay::Friday => date.weekday() == Weekday::Fri,
            TripleDay::None => false,
        };
        if profile.weekend_nights || !weekend {
            if let Some(at) = profile.rollover_anchor.open_at(date) {
                if at > opened_at && at <= now {
                    nights += if triple { 3.0 } else { 1.0 };
                }
            }
        }
        match date.succ_opt() {
            Some(next) => date = next,
            None => break,
        }
    }
    nights
}

/// The execution fields a fill and an order check need (56.6). `tick_value` is
/// in the symbol's quote currency; `PaperBroker::set_conversion` turns it into
/// the account's currency at the trade's time. A zero `lot_step` means the
/// symbol has no grid check, and `max_lot` defaults to no maximum.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct ExecutionSpec {
    pub tick_size: f64,
    pub tick_value: f64,
    pub contract_size: f64,
    pub lot_step: f64,
    pub min_lot: f64,
    pub max_lot: f64,
    /// The closest a stop or take may sit to the order price or entry.
    pub min_stop: f64,
}

impl Default for ExecutionSpec {
    fn default() -> Self {
        Self {
            tick_size: 0.0,
            tick_value: 0.0,
            contract_size: 1.0,
            lot_step: 0.0,
            min_lot: 0.0,
            max_lot: f64::MAX,
            min_stop: 0.0,
        }
    }
}

/// One position per symbol (netting) or one per fill (hedging).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AccountingMode {
    Hedging,
    Netting,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OrderType {
    Market,
    Limit,
    Stop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OrderStatus {
    Working,
    Filled,
    Cancelled,
    Rejected,
    /// The request went out and no answer came back: the order may be live.
    /// The adapter never retries it; reconciliation resolves it by client id.
    Unknown,
}

/// How reconciliation closes an unknown order (docs/design/BROKER_GATEWAY.md §4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnknownResolution {
    /// The venue holds the order or position: take its side into the book.
    Adopted,
    /// The venue has nothing for the client id: free the key and drop the row.
    NotDelivered,
}

/// Whether quotes arrive by themselves or the server has to poll.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Delivery {
    Stream,
    Poll,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RateLimits {
    pub per_second: u32,
    pub per_minute: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    pub mode: AccountingMode,
    pub partial_close: bool,
    pub modify_sl_tp: bool,
    pub delivery: Delivery,
    /// How far back the platform serves candles, in days.
    pub history_depth_days: u32,
    pub rate_limits: RateLimits,
    /// Equity, drawdown and margin come from the platform, not from us.
    pub account_metrics: bool,
    /// A live venue stays read-only until 57.7; the route refuses writes by
    /// this capability, never by guessing from the account label.
    #[serde(default)]
    pub read_only: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Account {
    pub id: AccountId,
    pub label: String,
    pub currency: String,
    pub mode: AccountingMode,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Balance {
    pub balance: f64,
    pub equity: f64,
    pub margin_used: f64,
    pub free_margin: f64,
    /// Positions the last mark could not convert into the account currency,
    /// so the equity above is missing their P&L (70.16). Named, not silently
    /// flat.
    #[serde(default)]
    pub unpriced: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Position {
    pub id: PositionId,
    pub symbol: String,
    pub side: Side,
    pub lots: f64,
    pub entry: f64,
    pub stop: Option<f64>,
    pub take: Option<f64>,
    pub opened_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Order {
    pub id: OrderId,
    pub symbol: String,
    pub side: Side,
    pub kind: OrderType,
    pub lots: f64,
    pub price: Option<f64>,
    pub stop: Option<f64>,
    pub take: Option<f64>,
    pub status: OrderStatus,
    pub created_at: i64,
    pub filled_at: Option<i64>,
    pub idempotency_key: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrderIntent {
    pub symbol: String,
    pub side: Side,
    pub kind: OrderType,
    pub lots: f64,
    pub price: Option<f64>,
    pub stop: Option<f64>,
    pub take: Option<f64>,
}

/// Only the fields that are set change; the rest stay as they were.
fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OrderPatch {
    pub price: Option<f64>,
    pub stop: Option<f64>,
    pub take: Option<f64>,
    pub lots: Option<f64>,
    /// Explicit removal of the stop; distinct from an absent `stop`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub clear_stop: bool,
    /// Explicit removal of the take; distinct from an absent `take`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub clear_take: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PartClose {
    pub position_id: PositionId,
    pub lots: f64,
}

/// The response label for a market order that filled before its stop/take
/// could be set (70.24): the order succeeded, the position is naked.
pub const OPEN_WITHOUT_PROTECTION: &str = "open without protection";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlaceAck {
    pub order_id: OrderId,
    pub status: OrderStatus,
    /// Set when the order filled at once (a market order on a known quote).
    pub filled_price: Option<f64>,
    /// The lots the venue actually filled when the order filled (70.27).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filled_lots: Option<f64>,
    /// The position an unprotected fill opened; the response names it so the
    /// owner can set protection or close it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position_id: Option<PositionId>,
    /// `open without protection` when the fill succeeded but its stop/take
    /// could not be set. Not an error: the position exists without protection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    /// The venue's refusal or lost amend reason behind `warning`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BrokerError {
    UnknownAccount,
    UnknownOrder,
    /// The key was already used for a different intent.
    IdempotencyReuseMismatch,
    TooLarge,
    NotSupported,
    /// The platform (or the paper broker's own rules) refused the order.
    Rejected(String),
    /// The venue is live and stays read-only until 57.7.
    ReadOnly(String),
    /// Credentials or the handshake were refused by the venue.
    Auth(String),
    /// The gateway spoke another protocol version (72.3). One named error at
    /// connect time, never a silent attempt to speak it anyway.
    ProtocolVersionMismatch {
        expected: u32,
        got: u32,
    },
    /// The owner's account label and the gateway's attested environment are
    /// not the same kind of account (70.27).
    EnvironmentMismatch {
        label: String,
        environment: String,
    },
    /// The write went out and no answer came back. The order may be live: the
    /// trader looks at the account before trying again, and the adapter keeps
    /// the key, so a retry of the same key cannot send a second order.
    UnknownOutcome(String),
}

impl std::fmt::Display for BrokerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BrokerError::UnknownAccount => f.write_str("the broker does not know this account"),
            BrokerError::UnknownOrder => f.write_str("no such order or position"),
            BrokerError::IdempotencyReuseMismatch => {
                f.write_str("this idempotency key belongs to a different order")
            }
            BrokerError::TooLarge => f.write_str("the close is larger than the position"),
            BrokerError::NotSupported => f.write_str("the broker does not support this action"),
            BrokerError::Rejected(reason) => write!(f, "the broker refused the order: {reason}"),
            BrokerError::ReadOnly(reason) => write!(f, "the account is read-only: {reason}"),
            BrokerError::Auth(reason) => write!(f, "the venue refused the credential: {reason}"),
            BrokerError::ProtocolVersionMismatch { expected, got } => write!(
                f,
                "the gateway speaks protocol v{got}, this build needs v{expected}"
            ),
            BrokerError::EnvironmentMismatch { label, environment } => write!(
                f,
                "environment_mismatch: the account label says {label} but the gateway says {environment}"
            ),
            BrokerError::UnknownOutcome(reason) => {
                write!(f, "the order outcome is unknown: {reason}")
            }
        }
    }
}

impl std::error::Error for BrokerError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CloseReason {
    Partial,
    Full,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Deal {
    pub position_id: PositionId,
    pub symbol: String,
    pub ts: i64,
    pub kind: FillKind,
    /// The side of this execution: a buy position closes with a sell.
    pub side: Side,
    pub price: f64,
    pub lots: f64,
    /// The venue's own gross for this execution, when it gave one.
    pub gross: Option<f64>,
    pub commission: f64,
    pub swap: f64,
    /// This deal's swap was charged the forex default because its symbol had
    /// no swap profile (56.15). The code is `SWAP_PROFILE_DEFAULT`.
    #[serde(default)]
    pub swap_fallback: bool,
    /// The venue did not say what this execution cost, so `commission`/`swap`
    /// above are missing rather than zero (70.17, 72.3).
    #[serde(default)]
    pub costs_unknown: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum BrokerEvent {
    Filled {
        order_id: OrderId,
        /// The position this execution touched, when the adapter knows it.
        #[serde(default)]
        position_id: Option<PositionId>,
        symbol: String,
        side: Side,
        price: f64,
        lots: f64,
        /// The cost of this execution: positive, as `Deal.commission`.
        #[serde(default)]
        commission: f64,
        /// Overnight financing charged on this execution, positive as a cost
        /// and negative as a credit (70.3). An entry carries none. Missing in
        /// an event written before the field existed.
        #[serde(default)]
        swap: f64,
        /// The venue did not say what this execution cost, so the numbers
        /// above are missing rather than zero (70.17).
        #[serde(default)]
        costs_unknown: bool,
        /// The venue did not state when the entry happened, so `ts` is only a
        /// placeholder, not an entry time (70.26 (5)).
        #[serde(default)]
        entry_time_unknown: bool,
        ts: i64,
    },
    Closed {
        position_id: PositionId,
        price: f64,
        lots: f64,
        reason: CloseReason,
        /// The venue's own gross for this close, in the account's currency
        /// (70.20). `None` lets the journal derive it from the fills.
        #[serde(default)]
        gross: Option<f64>,
        /// The cost of this execution: positive, as `Deal.commission`.
        #[serde(default)]
        commission: f64,
        /// Overnight financing charged on this close, positive as a cost and
        /// negative as a credit (70.3).
        #[serde(default)]
        swap: f64,
        /// The venue did not say what this close cost, so the numbers above
        /// are missing rather than zero (70.17).
        #[serde(default)]
        costs_unknown: bool,
        ts: i64,
    },
    Cancelled {
        order_id: OrderId,
        ts: i64,
    },
    /// A refusal is a fact to report, never a panic.
    Rejected {
        idempotency_key: String,
        reason: String,
        ts: i64,
    },
    Disconnected {
        reason: String,
        ts: i64,
    },
}

pub trait BrokerAdapter: Send {
    /// True only for an in-memory simulator. The PIN exemption follows this,
    /// never the account's `platform` or `label` string.
    fn simulated(&self) -> bool {
        false
    }
    /// Probe the platform with the credentials this adapter was built from.
    /// The error text is shown to the owner, so it must never contain the
    /// credential itself (39.2).
    fn test_connection(&mut self) -> Result<(), String>;
    fn capabilities(&self) -> Capabilities;
    fn accounts(&self) -> Vec<Account>;
    fn balance(&self, account: &str) -> Option<Balance>;
    fn positions(&self, account: &str) -> Vec<Position>;
    fn orders(&self, account: &str) -> Vec<Order>;
    fn place(
        &mut self,
        account: &str,
        intent: &OrderIntent,
        idempotency_key: &str,
    ) -> Result<PlaceAck, BrokerError>;
    fn modify(&mut self, account: &str, id: &str, patch: &OrderPatch) -> Result<(), BrokerError>;
    fn cancel(&mut self, account: &str, id: &str) -> Result<(), BrokerError>;
    fn close(&mut self, account: &str, part: &PartClose) -> Result<(), BrokerError>;
    /// Everything that happened since the last call, oldest first.
    fn events(&mut self) -> Vec<BrokerEvent>;
    /// 72.2: close an unanswered `place` by its client order id. Reconciliation
    /// calls this only after checking the venue; adapters that never send a
    /// live order leave it unsupported.
    fn resolve_unknown(
        &mut self,
        _account: &str,
        _client_order_id: &str,
        _resolution: UnknownResolution,
    ) -> Result<(), BrokerError> {
        Err(BrokerError::NotSupported)
    }
    /// Executions since `since`, for backfill and reconciliation. The journal
    /// stores them idempotently, so a wider window is safe.
    fn deals(&self, _account: &str, _since: i64) -> Vec<Deal> {
        Vec::new()
    }
    /// Refresh the snapshot and balance from the venue. Called by
    /// reconciliation before comparing and by the routes after a write when
    /// the adapter has no event stream.
    fn sync(&mut self, _account: &str) -> Result<(), BrokerError> {
        Ok(())
    }
    /// A new quote: fills working orders. Ignored by a polling adapter whose
    /// server does the polling itself.
    fn on_tick(&mut self, symbol: &str, bid: f64, ask: f64);
}

fn default_conversion_ttl() -> i64 {
    120
}

/// Trading hours of one symbol (70.23): intervals in seconds from Sunday 00:00
/// in `timezone`, plus the venue's holiday closures. A symbol without hours is
/// always open.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MarketHours {
    pub schedule: Vec<(i64, i64)>,
    pub timezone: String,
    #[serde(default)]
    pub holidays: Vec<MarketHoliday>,
}

/// One holiday closure: days since 1970-01-01, an optional window inside that
/// day, and whether it repeats every year on the same month and day.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarketHoliday {
    pub day: i64,
    pub start_second: Option<i64>,
    pub end_second: Option<i64>,
    pub recurring: bool,
}

impl MarketHoliday {
    /// Whether this holiday closes the market at `date` and `seconds_of_day`
    /// (seconds from local midnight). A holiday without a window closes the
    /// whole day; a recurring one matches the same month and day every year.
    fn covers(&self, date: NaiveDate, seconds_of_day: i64) -> bool {
        let Some(epoch) = NaiveDate::from_ymd_opt(1970, 1, 1) else {
            return false;
        };
        let Some(holiday) = epoch.checked_add_signed(Duration::days(self.day)) else {
            return false;
        };
        let same_day = if self.recurring {
            (date.month(), date.day()) == (holiday.month(), holiday.day())
        } else {
            date == holiday
        };
        if !same_day {
            return false;
        }
        match (self.start_second, self.end_second) {
            (None, None) => true,
            (start, end) => {
                let start = start.unwrap_or(0);
                let end = end.unwrap_or(86_400);
                if start <= end {
                    seconds_of_day >= start && seconds_of_day < end
                } else {
                    seconds_of_day >= start || seconds_of_day < end
                }
            }
        }
    }
}

impl MarketHours {
    /// Whether the market is open at `now` UTC. Schedule intervals are seconds
    /// from Sunday 00:00 in the symbol's own timezone; a holiday closure wins.
    pub fn is_open(&self, now: i64) -> bool {
        let Some(utc) = Utc.timestamp_opt(now, 0).single() else {
            return true;
        };
        let tz: chrono_tz::Tz = self.timezone.parse().unwrap_or(chrono_tz::UTC);
        let local = utc.with_timezone(&tz);
        let seconds_of_day = i64::from(local.num_seconds_from_midnight());
        if self
            .holidays
            .iter()
            .any(|holiday| holiday.covers(local.date_naive(), seconds_of_day))
        {
            return false;
        }
        let week = i64::from(local.weekday().num_days_from_sunday());
        let seconds = week * 86_400 + seconds_of_day;
        self.schedule.iter().any(|(start, end)| {
            if start <= end {
                seconds >= *start && seconds < *end
            } else {
                seconds >= *start || seconds < *end
            }
        })
    }
}

/// In-memory broker that fills on the tick bus. State serialises to JSON, so
/// `ocd` can keep it in sqlite and survive a restart.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PaperBroker {
    capabilities: Capabilities,
    account: Account,
    balance: Balance,
    orders: Vec<Order>,
    positions: Vec<Position>,
    events: Vec<BrokerEvent>,
    /// idempotency key → order id.
    seen: HashMap<String, String>,
    /// 72.2: keys whose place answer never came; the order may be live.
    #[serde(default)]
    unknown: HashMap<String, OrderIntent>,
    /// Test seam: the next place loses its answer before execution.
    #[serde(default)]
    force_unknown_next: bool,
    /// symbol → (bid, ask).
    quotes: HashMap<String, (f64, f64)>,
    /// symbol → the timestamp the quote arrived at (70.20).
    #[serde(default)]
    quote_times: HashMap<String, i64>,
    /// How old a converter quote may be before a cross pair is unpriced
    /// (70.20, 70.23); a closed market holds its last quote.
    #[serde(default = "default_conversion_ttl")]
    conversion_ttl: i64,
    /// The clock quote freshness is measured against (70.20). Zero falls back
    /// to `now`; requests set it to wall time without moving event timestamps.
    #[serde(default)]
    fresh_at: i64,
    /// What a fill costs (52.3); the default is a free, frictionless fill.
    #[serde(default)]
    costs: CostModel,
    /// symbol → contract spec, used to value a closing deal.
    #[serde(default)]
    specs: HashMap<String, SymbolSpec>,
    /// symbol → execution spec: lot grid, minimum and maximum (56.6).
    #[serde(default)]
    exec_specs: HashMap<String, ExecutionSpec>,
    /// symbol → units of the account's currency per quote unit (56.6).
    #[serde(default)]
    conversions: HashMap<String, f64>,
    /// symbol → the currency the venue quotes it in, learned from the
    /// instrument list (70.16). Empty falls back to the ticker's suffix.
    #[serde(default)]
    quote_currencies: HashMap<String, String>,
    /// canonical pair → its trading hours (70.23). Absent is always open.
    #[serde(default)]
    market_hours: HashMap<String, MarketHours>,
    /// Account leverage; zero means margin is not checked.
    #[serde(default)]
    leverage: f64,
    /// What the account was funded with. Drawdown (52.1) is measured from it;
    /// a state written before this field falls back to the current balance.
    #[serde(default)]
    initial_balance: f64,
    #[serde(default)]
    deals: Vec<Deal>,
    now: i64,
    next_id: u64,
}

impl PaperBroker {
    pub fn new(mode: AccountingMode, id: &str, label: &str, balance: f64) -> Self {
        PaperBroker {
            capabilities: Capabilities {
                mode,
                partial_close: true,
                modify_sl_tp: true,
                delivery: Delivery::Stream,
                history_depth_days: 3650,
                rate_limits: RateLimits {
                    per_second: 0,
                    per_minute: 0,
                },
                account_metrics: true,
                read_only: false,
            },
            account: Account {
                id: id.to_owned(),
                label: label.to_owned(),
                currency: "USD".to_owned(),
                mode,
            },
            balance: Balance {
                balance,
                equity: balance,
                margin_used: 0.0,
                free_margin: balance,
                unpriced: Vec::new(),
            },
            initial_balance: balance,
            orders: Vec::new(),
            positions: Vec::new(),
            events: Vec::new(),
            seen: HashMap::new(),
            unknown: HashMap::new(),
            force_unknown_next: false,
            quotes: HashMap::new(),
            quote_times: HashMap::new(),
            conversion_ttl: 120,
            fresh_at: 0,
            costs: CostModel::default(),
            specs: HashMap::new(),
            exec_specs: HashMap::new(),
            conversions: HashMap::new(),
            quote_currencies: HashMap::new(),
            market_hours: HashMap::new(),
            leverage: 0.0,
            deals: Vec::new(),
            now: 0,
            next_id: 0,
        }
    }

    /// The swap profile of `symbol`: the one on its spec, else the forex
    /// default. `has_swap_profile` says which, so the caller can name it.
    fn swap_profile(&self, symbol: &str) -> SwapProfile {
        self.specs
            .get(symbol)
            .and_then(|spec| spec.swap)
            .unwrap_or(SwapProfile::FOREX)
    }

    /// Whether `symbol` carries its own swap profile (56.15). A `false` here
    /// means the next close charges the forex default and owes a note.
    pub fn has_swap_profile(&self, symbol: &str) -> bool {
        self.specs
            .get(symbol)
            .is_some_and(|spec| spec.swap.is_some())
    }

    /// The cost model the fills of this account pay (52.3).
    pub fn set_costs(&mut self, costs: CostModel) {
        self.costs = costs;
    }

    /// One pip of this symbol. A five-digit FX pair ticks at `1e-5` and a pip
    /// is ten ticks; a JPY pair (`1e-3`) or a metal/`1e-2` quote uses `0.01`.
    /// ponytail: a symbol with no spec reads as FX; the spec is set on every
    /// path that can fill.
    fn pip_of(&self, symbol: &str) -> f64 {
        let tick = self
            .exec_specs
            .get(symbol)
            .map(|spec| spec.tick_size)
            .or_else(|| self.specs.get(symbol).map(|spec| spec.tick_size))
            .unwrap_or(0.0);
        if tick >= 1e-3 {
            0.01
        } else {
            PIP
        }
    }

    /// The costed bid and ask. `fixed` with a spread set ignores the feed's own
    /// spread and puts half the model's on each side of the mid, so a round
    /// trip costs exactly the model's spread whatever the venue charges. A
    /// zero spread, and `archive`, keep the tick as it is: the feed's spread is
    /// then the cost. Fills, protective exits and equity read this; the chart
    /// and the order checks read the raw quote.
    fn costed_quote(&self, symbol: &str) -> Option<(f64, f64)> {
        let (bid, ask) = self.quote(symbol)?;
        if self.costs.spread == "fixed" && self.costs.spread_pips > 0.0 {
            let half = self.costs.half_spread(self.pip_of(symbol));
            let mid = (bid + ask) / 2.0;
            return Some((mid - half, mid + half));
        }
        Some((bid, ask))
    }

    /// A market execution at the costed price of this side, slipped against
    /// the order.
    fn market_price(&self, side: Side, symbol: &str) -> Option<f64> {
        let (bid, ask) = self.costed_quote(symbol)?;
        let price = match side {
            Side::Buy => ask,
            Side::Sell => bid,
        };
        Some(self.costs.slip(side, price, self.pip_of(symbol)))
    }

    /// The journal values a closing deal with this spec; without one the deal
    /// carries no gross and the journal's own spec is used.
    pub fn set_symbol_spec(&mut self, symbol: &str, spec: SymbolSpec) {
        self.specs.insert(symbol.to_owned(), spec);
    }

    /// The lot grid and limits the order checks reject by (56.6).
    pub fn set_execution_spec(&mut self, symbol: &str, spec: ExecutionSpec) {
        self.exec_specs.insert(symbol.to_owned(), spec);
    }

    /// The cross rate at the trade's time: account currency per quote unit.
    /// Production reads the live converting pair instead; this is the explicit
    /// override a fixture or a replay uses when it already has the rate.
    pub fn set_conversion(&mut self, symbol: &str, rate: f64) {
        self.conversions.insert(symbol.to_owned(), rate);
    }

    /// The account currency this broker books in.
    pub fn currency(&self) -> &str {
        &self.account.currency
    }

    /// The venue's own quote currency for `symbol` (70.16). The symbol's
    /// ticker is only the fallback: `USOIL` and `NATGAS` do not spell theirs.
    pub fn set_quote_currency(&mut self, symbol: &str, currency: &str) {
        if !currency.is_empty() {
            self.quote_currencies
                .insert(symbol.to_owned(), currency.to_ascii_uppercase());
        }
    }

    fn quote_of(&self, symbol: &str) -> Option<String> {
        self.quote_currencies
            .get(symbol)
            .cloned()
            .or_else(|| crate::costs::quoted_in(symbol))
    }

    /// The canonical pairs that convert `symbol`'s quote into the account's
    /// currency, direct first. Empty when the quote already is the account's.
    pub fn conversion_pairs(&self, symbol: &str) -> Vec<String> {
        let Some(quote) = self.quote_of(symbol) else {
            return Vec::new();
        };
        let account = self.account.currency.as_str();
        if quote == account {
            return Vec::new();
        }
        vec![format!("{quote}{account}"), format!("{account}{quote}")]
    }

    /// How long a converter quote stays fresh while the market is open.
    pub fn set_conversion_ttl(&mut self, seconds: i64) {
        self.conversion_ttl = seconds.max(0);
    }

    /// Teach the broker a symbol's trading hours (70.23). The key is the
    /// canonical pair, so the venue's spelling does not matter.
    pub fn set_market_hours(&mut self, symbol: &str, hours: MarketHours) {
        self.market_hours.insert(canonical_pair(symbol), hours);
    }

    /// The clock quote freshness is measured against: request wall time when
    /// older states set it, else the broker's own tick clock.
    fn freshness_now(&self) -> i64 {
        if self.fresh_at > 0 {
            self.fresh_at
        } else {
            self.now
        }
    }

    /// Whether the quote of `symbol` may still value a cross pair. While the
    /// symbol's market is closed its last quote is held; an open market (or a
    /// symbol without hours, treated as always open) makes a quote older than
    /// the limit stale. An untimed quote written by an older state is stale.
    fn quote_is_fresh(&self, symbol: &str) -> bool {
        let now = self.freshness_now();
        if self
            .market_hours
            .get(&canonical_pair(symbol))
            .is_some_and(|hours| !hours.is_open(now))
        {
            return true;
        }
        self.quote_times
            .get(symbol)
            .is_some_and(|ts| now.saturating_sub(*ts) <= self.conversion_ttl)
    }

    /// How old the pair's newest quote is, when there is one at all.
    fn quote_age(&self, pair: &str) -> Option<i64> {
        let now = self.freshness_now();
        self.quotes
            .keys()
            .filter(|symbol| canonical_pair(symbol) == pair)
            .filter_map(|symbol| self.quote_times.get(symbol))
            .map(|ts| now.saturating_sub(*ts))
            .min()
    }

    fn no_fresh_quote(&self, direct: &str, inverse: &str) -> String {
        let newest = match (self.quote_age(direct), self.quote_age(inverse)) {
            (Some(age), Some(other)) if other < age => (inverse, other),
            (Some(age), _) => (direct, age),
            (None, Some(age)) => (inverse, age),
            (None, None) => {
                return format!(
                    "conversion: no fresh quote for {direct}: no quote, limit {} s",
                    self.conversion_ttl
                )
            }
        };
        format!(
            "conversion: no fresh quote for {}: quote age {} s, limit {} s",
            newest.0, newest.1, self.conversion_ttl
        )
    }

    /// The rate that turns `symbol`'s quote-currency P&L into the account's
    /// currency. `set_conversion` wins; otherwise the live quote of the
    /// converting pair does. A missing pair is a named refusal, never 1.0.
    pub fn conversion(&self, symbol: &str) -> Result<f64, String> {
        if let Some(rate) = self.conversions.get(symbol) {
            return Ok(*rate);
        }
        let Some(quote) = self.quote_of(symbol) else {
            return Err(format!("conversion: {symbol} has no quote currency"));
        };
        let account = self.account.currency.as_str();
        if quote == account {
            return Ok(1.0);
        }
        let direct = format!("{quote}{account}");
        if let Some(rate) = self.mid_of(&direct) {
            // A zero or crossed converter is missing data, not a free rate.
            if rate > 0.0 {
                return Ok(rate);
            }
        }
        let inverse = format!("{account}{quote}");
        if let Some(rate) = self.mid_of(&inverse) {
            if rate > 0.0 {
                return Ok(1.0 / rate);
            }
        }
        Err(self.no_fresh_quote(&direct, &inverse))
    }

    fn mid_of(&self, pair: &str) -> Option<f64> {
        self.quotes.iter().find_map(|(symbol, quote)| {
            (canonical_pair(symbol) == pair && self.quote_is_fresh(symbol))
                .then(|| (quote.0 + quote.1) / 2.0)
        })
    }

    pub fn set_leverage(&mut self, leverage: f64) {
        self.leverage = if leverage.is_finite() && leverage > 0.0 {
            leverage
        } else {
            0.0
        };
    }

    /// The symbols whose mark has no converting rate, so `equity` skips their
    /// P&L. `balance` names them to the card and the margin check refuses a new
    /// order while they exist (70.16).
    pub fn unpriced(&self) -> Vec<String> {
        let mut missing: Vec<String> = self
            .positions
            .iter()
            .filter(|position| self.conversion(&position.symbol).is_err())
            .map(|position| position.symbol.clone())
            .collect();
        missing.sort();
        missing.dedup();
        missing
    }

    /// The rate, or zero when the converting pair has no quote: a mark that
    /// cannot be valued stays flat rather than inventing a 1.0 rate. Order,
    /// modify and close refuse by name before they reach this.
    fn conversion_of(&self, symbol: &str) -> f64 {
        self.conversion(symbol).unwrap_or_default()
    }

    fn contract_size(&self, symbol: &str) -> f64 {
        self.exec_specs
            .get(symbol)
            .map(|spec| spec.contract_size)
            .or_else(|| self.specs.get(symbol).map(|spec| spec.contract_size))
            .unwrap_or(1.0)
    }

    /// Margin the book occupies: open positions at their entries plus working
    /// orders at their own price, so a ladder cannot all fill on one tick with
    /// each rung passing the check alone (70.16). Zero without leverage.
    fn margin_used_now(&self) -> f64 {
        if self.leverage <= 0.0 {
            return 0.0;
        }
        let held = self.positions.iter().map(|position| {
            position.lots * self.contract_size(&position.symbol) * position.entry / self.leverage
                * self.conversion_of(&position.symbol)
        });
        let reserved = self
            .orders
            .iter()
            .filter(|order| order.status == OrderStatus::Working)
            .filter_map(|order| {
                let price = order.price.or_else(|| {
                    self.quote(&order.symbol)
                        .map(|(bid, ask)| match order.side {
                            Side::Buy => ask,
                            Side::Sell => bid,
                        })
                })?;
                Some(self.margin_for(&order.symbol, order.lots, price))
            });
        held.chain(reserved).sum()
    }

    /// Free margin a new order needs, checked at placement, not at fill: a
    /// working order that later cannot be margin is still refused at the gate.
    fn margin_for(&self, symbol: &str, lots: f64, price: f64) -> f64 {
        if self.leverage <= 0.0 {
            return 0.0;
        }
        lots * self.contract_size(symbol) * price / self.leverage * self.conversion_of(symbol)
    }

    fn deal_gross(
        &self,
        symbol: &str,
        side: Side,
        entry: f64,
        exit: f64,
        lots: f64,
    ) -> Option<f64> {
        let spec = self.specs.get(symbol)?;
        let rate = self.conversion(symbol).ok()?;
        let ticks = match side {
            Side::Buy => (exit - entry) / spec.tick_size,
            Side::Sell => (entry - exit) / spec.tick_size,
        };
        Some(ticks * spec.tick_value * lots * rate)
    }

    pub fn hedging(id: &str, label: &str, balance: f64) -> Self {
        Self::new(AccountingMode::Hedging, id, label, balance)
    }

    pub fn netting(id: &str, label: &str, balance: f64) -> Self {
        Self::new(AccountingMode::Netting, id, label, balance)
    }

    /// The clock the events carry. Tests and the server set it from the tick;
    /// quote freshness follows it unless a request sets a fresher wall time.
    pub fn set_time(&mut self, ts: i64) {
        self.now = ts;
        self.fresh_at = ts;
    }

    /// The clock quote freshness is measured against, without moving the
    /// event clock (70.20).
    pub fn set_freshness_time(&mut self, ts: i64) {
        self.fresh_at = ts;
    }

    /// The paper broker starts in USD; a paper account created with another
    /// currency keeps its balance in that currency (44.2).
    /// Balance plus the open positions at the last quote; a position without
    /// a quote or a spec counts as flat.
    pub fn equity(&self) -> f64 {
        let mut equity = self.balance.balance;
        for position in &self.positions {
            // The costed quote, not the raw one: the spread it would take to
            // close is already lost, so equity is what a close would realise.
            let Some((bid, ask)) = self.costed_quote(&position.symbol) else {
                continue;
            };
            let price = match position.side {
                Side::Buy => bid,
                Side::Sell => ask,
            };
            if let Some(gross) = self.deal_gross(
                &position.symbol,
                position.side,
                position.entry,
                price,
                position.lots,
            ) {
                equity += gross;
            }
        }
        equity
    }

    /// Credit a deal to the account, then keep it. Realized PnL is the
    /// balance's business: a closed loss must lower the balance, or equity
    /// would be back at the funded amount and the drawdown limit blind to it.
    fn book(&mut self, deal: Deal) {
        self.balance.balance += deal.gross.unwrap_or_default() - deal.commission - deal.swap;
        self.deals.push(deal);
    }

    /// A deposit (positive) or a withdrawal (negative), inside the current
    /// period. The funded reference moves with it, so a top-up is not read as
    /// profit and a withdrawal is not read as a loss.
    pub fn adjust_balance(&mut self, delta: f64) {
        self.balance.balance += delta;
        self.balance.equity += delta;
        self.initial_balance += delta;
    }

    /// A new period at `amount` (52.2): every position and working order is
    /// gone and realized history starts empty. The equity rows keep their own
    /// record; the caller bumps the account's period.
    pub fn reset(&mut self, amount: f64) -> Result<(), BrokerError> {
        if !amount.is_finite() || amount <= 0.0 {
            return Err(BrokerError::Rejected(
                "a reset needs a positive balance".to_owned(),
            ));
        }
        if !self.positions.is_empty() {
            return Err(BrokerError::Rejected(
                "close every position before a reset".to_owned(),
            ));
        }
        self.orders.clear();
        self.deals.clear();
        self.events.clear();
        self.balance.balance = amount;
        self.balance.equity = amount;
        self.balance.free_margin = amount;
        self.initial_balance = amount;
        Ok(())
    }

    /// The account this broker runs: a clone keeps its currency and mode.
    pub fn account(&self) -> &Account {
        &self.account
    }

    /// The funded amount: the reference for the total-drawdown limit.
    pub fn initial_balance(&self) -> f64 {
        if self.initial_balance > 0.0 {
            self.initial_balance
        } else {
            self.balance.balance
        }
    }

    pub fn set_currency(&mut self, currency: &str) {
        self.account.currency = currency.to_owned();
    }

    /// Close a position in full at `price`: one `Exit` deal, one `Closed`.
    fn exit(&mut self, index: usize, price: f64) -> BrokerEvent {
        let position = self.positions.remove(index);
        let gross = self.deal_gross(
            &position.symbol,
            position.side,
            position.entry,
            price,
            position.lots,
        );
        let profile = self.swap_profile(&position.symbol);
        let swap_fallback = !self.has_swap_profile(&position.symbol);
        let swap = self.costs.swap(
            profile,
            position.side,
            position.opened_at,
            self.now,
            position.lots,
        );
        self.book(Deal {
            position_id: position.id.clone(),
            symbol: position.symbol,
            ts: self.now,
            kind: FillKind::Exit,
            side: position.side.opposite(),
            price,
            lots: position.lots,
            gross,
            commission: self.costs.commission(position.lots),
            swap,
            swap_fallback,
            costs_unknown: false,
        });
        let event = BrokerEvent::Closed {
            position_id: position.id,
            price,
            lots: position.lots,
            reason: CloseReason::Full,
            gross,
            commission: self.costs.commission(position.lots),
            swap,
            costs_unknown: false,
            ts: self.now,
        };
        self.events.push(event.clone());
        event
    }

    /// A stop or a take the market has reached: a long closes at the bid, a
    /// short at the ask, exactly like a manual close. No event when neither is
    /// hit, and a position with no protective order is never touched.
    fn check_protective(&mut self) {
        let reached: Vec<(String, f64)> = self
            .positions
            .iter()
            .enumerate()
            .filter_map(|(index, position)| {
                // A stop the book cannot value stays open and is named in
                // `Balance.unpriced`; closing it would book a zero P&L and
                // still charge the costs (70.16).
                if self.conversion(&position.symbol).is_err() {
                    return None;
                }
                // The same costed quote as the working-order path, so the two
                // stop paths cannot disagree about the level that was reached.
                let (bid, ask) = self.costed_quote(&position.symbol)?;
                let price = position.side.close_price(bid, ask);
                let stop = position.stop.is_some_and(|stop| match position.side {
                    Side::Buy => price <= stop,
                    Side::Sell => price >= stop,
                });
                if stop {
                    // A stop is a market exit: it fills where it gapped to.
                    return Some((position.id.clone(), self.close_price_of(index)));
                }
                let take = position.take.is_some_and(|take| match position.side {
                    Side::Buy => price >= take,
                    Side::Sell => price <= take,
                });
                if take {
                    // A take is a limit exit: it fills at its own level, not at
                    // a price the market gapped through (70.16, finding 13).
                    return Some((position.id.clone(), position.take.expect("take checked")));
                }
                None
            })
            .collect();
        for (id, price) in reached {
            if let Some(index) = self.positions.iter().position(|position| position.id == id) {
                self.exit(index, price);
            }
        }
    }

    /// The price a position closes at right now: the costed bid for a long,
    /// the costed ask for a short, slipped against the closing side.
    fn close_price_of(&self, index: usize) -> f64 {
        let position = &self.positions[index];
        let (bid, ask) = self
            .costed_quote(&position.symbol)
            .unwrap_or((position.entry, position.entry));
        let price = position.side.close_price(bid, ask);
        self.costs.slip(
            position.side.opposite(),
            price,
            self.pip_of(&position.symbol),
        )
    }

    /// 72.2: the next `place` loses its answer, as a remote adapter would.
    pub fn simulate_unknown_next(&mut self) {
        self.force_unknown_next = true;
    }

    /// A dropped connection: report it, keep the book.
    pub fn simulate_disconnect(&mut self, reason: &str) {
        self.events.push(BrokerEvent::Disconnected {
            reason: reason.to_owned(),
            ts: self.now,
        });
    }

    fn id(&mut self, prefix: &str) -> String {
        self.next_id += 1;
        format!("{prefix}{}", self.next_id)
    }

    fn quote(&self, symbol: &str) -> Option<(f64, f64)> {
        self.quotes.get(symbol).copied()
    }

    fn reject(&mut self, key: &str, reason: impl Into<String>) -> BrokerError {
        let reason = reason.into();
        self.events.push(BrokerEvent::Rejected {
            idempotency_key: key.to_owned(),
            reason: reason.clone(),
            ts: self.now,
        });
        BrokerError::Rejected(reason)
    }

    /// The price this order would fill at right now, when the market has
    /// reached it: a buy pays the ask, a sell hits the bid. A market order is
    /// always reached, so one that arrived before the first quote fills on it.
    fn fill_price(&self, order: &Order) -> Option<f64> {
        if order.kind == OrderType::Market {
            return self.market_price(order.side, &order.symbol);
        }
        let (bid, ask) = self.costed_quote(&order.symbol)?;
        let (market, wanted) = match (order.side, order.kind) {
            (Side::Buy, OrderType::Limit) => (ask, order.price?),
            (Side::Sell, OrderType::Limit) => (bid, order.price?),
            (Side::Buy, OrderType::Stop) => (ask, order.price?),
            (Side::Sell, OrderType::Stop) => (bid, order.price?),
            (_, OrderType::Market) => (0.0, 0.0),
        };
        let reached = match (order.kind, order.side) {
            (OrderType::Limit, Side::Buy) => ask <= wanted,
            (OrderType::Limit, Side::Sell) => bid >= wanted,
            (OrderType::Stop, Side::Buy) => ask >= wanted,
            (OrderType::Stop, Side::Sell) => bid <= wanted,
            _ => false,
        };
        if reached && self.conversion(&order.symbol).is_err() {
            // The converter vanished while the order rested: leave it working
            // rather than fill at an unvalued rate.
            return None;
        }
        // A stop is a market order once reached, so it slips; a limit fills at
        // its price or better and never slips.
        reached.then(|| match order.kind {
            OrderType::Stop => self
                .costs
                .slip(order.side, market, self.pip_of(&order.symbol)),
            _ => market,
        })
    }

    /// Apply a fill: hedging opens a new position, netting grows, reduces or
    /// flips the one position of that symbol.
    /// Open one position and record its entry deal. The deal id is the
    /// position id, so the journal groups executions without a second table.
    fn open_position(
        &mut self,
        side: Side,
        symbol: &str,
        lots: f64,
        price: f64,
        stop: Option<f64>,
        take: Option<f64>,
    ) -> PositionId {
        let id = self.id("p");
        self.positions.push(Position {
            id: id.clone(),
            symbol: symbol.to_owned(),
            side,
            lots,
            entry: price,
            stop,
            take,
            opened_at: self.now,
        });
        self.book(Deal {
            position_id: id.clone(),
            symbol: symbol.to_owned(),
            ts: self.now,
            kind: FillKind::Entry,
            side,
            price,
            lots,
            gross: None,
            commission: self.costs.commission(lots),
            swap: 0.0,
            swap_fallback: false,
            costs_unknown: false,
        });
        id
    }

    /// Apply a fill: hedging opens a new position, netting grows, reduces or
    /// flips the one position of that symbol. Returns `(position_id, lots,
    /// commission)` for the `Filled` event. A netting flip splits the order:
    /// the closed part's commission is on the `Closed` event, and the
    /// remainder that opened a new position is on `Filled`, so no execution
    /// books its commission against the old id (70.16).
    fn apply_fill(&mut self, order: &Order, price: f64) -> (PositionId, f64, f64) {
        if self.capabilities.mode == AccountingMode::Hedging {
            return (
                self.open_position(
                    order.side,
                    &order.symbol,
                    order.lots,
                    price,
                    order.stop,
                    order.take,
                ),
                order.lots,
                self.costs.commission(order.lots),
            );
        }

        let Some(index) = self
            .positions
            .iter()
            .position(|position| position.symbol == order.symbol)
        else {
            return (
                self.open_position(
                    order.side,
                    &order.symbol,
                    order.lots,
                    price,
                    order.stop,
                    order.take,
                ),
                order.lots,
                self.costs.commission(order.lots),
            );
        };

        if self.positions[index].side == order.side {
            let position = &mut self.positions[index];
            let total = position.lots + order.lots;
            position.entry = (position.entry * position.lots + price * order.lots) / total;
            position.lots = total;
            let position_id = position.id.clone();
            self.book(Deal {
                position_id: position_id.clone(),
                symbol: order.symbol.clone(),
                ts: self.now,
                kind: FillKind::Add,
                side: order.side,
                price,
                lots: order.lots,
                gross: None,
                commission: self.costs.commission(order.lots),
                swap: 0.0,
                swap_fallback: false,
                costs_unknown: false,
            });
            return (position_id, order.lots, self.costs.commission(order.lots));
        }

        // Opposite side: close as much as there is, then flip the rest.
        let (closed, position_id, entry, empty, opened_at, side) = {
            let position = &mut self.positions[index];
            let closed = position.lots.min(order.lots);
            position.lots -= closed;
            (
                closed,
                position.id.clone(),
                position.entry,
                position.lots <= 1e-9,
                position.opened_at,
                position.side,
            )
        };
        let reason = if empty {
            CloseReason::Full
        } else {
            CloseReason::Partial
        };
        let gross = self.deal_gross(&order.symbol, order.side.opposite(), entry, price, closed);
        let profile = self.swap_profile(&order.symbol);
        let swap_fallback = !self.has_swap_profile(&order.symbol);
        let swap = self.costs.swap(profile, side, opened_at, self.now, closed);
        self.book(Deal {
            position_id: position_id.clone(),
            symbol: order.symbol.clone(),
            ts: self.now,
            kind: if empty {
                FillKind::Exit
            } else {
                FillKind::Partial
            },
            side: order.side,
            price,
            lots: closed,
            gross,
            commission: self.costs.commission(closed),
            swap,
            swap_fallback,
            costs_unknown: false,
        });
        self.events.push(BrokerEvent::Closed {
            position_id: position_id.clone(),
            price,
            lots: closed,
            reason,
            gross,
            commission: self.costs.commission(closed),
            swap,
            costs_unknown: false,
            ts: self.now,
        });
        if empty {
            self.positions.remove(index);
        }
        let remainder = order.lots - closed;
        if remainder > 1e-9 {
            let opened = self.open_position(
                order.side,
                &order.symbol,
                remainder,
                price,
                order.stop,
                order.take,
            );
            return (opened, remainder, self.costs.commission(remainder));
        }
        // A pure close already booked its commission on the deal and on the
        // `Closed` event; the `Filled` event must not book it again.
        (position_id, closed, 0.0)
    }

    fn fill(&mut self, order_id: &str, price: f64) {
        let Some(order) = self
            .orders
            .iter_mut()
            .find(|order| order.id == order_id && order.status == OrderStatus::Working)
        else {
            return;
        };
        order.status = OrderStatus::Filled;
        order.filled_at = Some(self.now);
        let filled = order.clone();
        let (position_id, lots, commission) = self.apply_fill(&filled, price);
        self.events.push(BrokerEvent::Filled {
            order_id: filled.id.clone(),
            position_id: Some(position_id),
            symbol: filled.symbol.clone(),
            side: filled.side,
            price,
            lots,
            commission,
            swap: 0.0,
            costs_unknown: false,
            entry_time_unknown: false,
            ts: self.now,
        });
    }

    fn account_ok(&self, account: &str) -> bool {
        account == self.account.id
    }

    /// The venue grid and limits of `symbol`, if it has one. The same check
    /// gates `place` and `modify`.
    fn check_spec(&self, symbol: &str, lots: f64) -> Result<(), String> {
        let Some(spec) = self.exec_specs.get(symbol) else {
            return Ok(());
        };
        if spec.min_lot > 0.0 && lots + 1e-12 < spec.min_lot {
            return Err(format!(
                "symbol spec: {lots} is below the {} lot minimum",
                spec.min_lot
            ));
        }
        if lots > spec.max_lot + 1e-12 {
            return Err(format!(
                "symbol spec: {lots} is above the {} lot maximum",
                spec.max_lot
            ));
        }
        if spec.lot_step > 0.0 {
            let steps = (lots / spec.lot_step).round();
            if (steps * spec.lot_step - lots).abs() > 1e-9 {
                return Err(format!(
                    "symbol spec: {lots} is not a multiple of {}",
                    spec.lot_step
                ));
            }
        }
        Ok(())
    }

    /// Free margin for one more order at `price`, or the quote's own side when
    /// a market order has no price. Zero leverage means margin is not modelled.
    fn check_margin(
        &self,
        symbol: &str,
        lots: f64,
        side: Side,
        price: Option<f64>,
    ) -> Result<(), String> {
        if self.leverage <= 0.0 {
            return Ok(());
        }
        if let Some(missing) = self.unpriced().first() {
            return Err(format!(
                "margin: the book cannot convert {missing}, free margin is unknown"
            ));
        }
        if !self.exec_specs.contains_key(symbol) {
            return Err(format!("margin: no execution spec for {symbol}"));
        }
        // Netting a position releases its margin; charging the closing order
        // as if it opened a new one would lock the trader in.
        let lots = if self.account.mode == AccountingMode::Netting {
            let held: f64 = self
                .positions
                .iter()
                .filter(|position| position.symbol == symbol && position.side != side)
                .map(|position| position.lots)
                .sum();
            (lots - held).max(0.0)
        } else {
            lots
        };
        let price = price.or_else(|| {
            self.costed_quote(symbol).map(|(bid, ask)| match side {
                Side::Buy => ask,
                Side::Sell => bid,
            })
        });
        let Some(price) = price else {
            return Err(format!("margin: no quote for {symbol} yet"));
        };
        let required = self.margin_for(symbol, lots, price);
        let free = self.equity() - self.margin_used_now();
        if required > free + 1e-9 {
            return Err(format!("margin: {required} needed, {free} free"));
        }
        Ok(())
    }
}

impl PaperBroker {
    /// A price, stop or take on a symbol's tick grid (70.20).
    fn check_tick(&self, symbol: &str, label: &str, value: f64) -> Result<(), String> {
        if !value.is_finite() {
            return Err(format!("modify: {label} must be finite"));
        }
        let Some(spec) = self.exec_specs.get(symbol) else {
            return Ok(());
        };
        if spec.tick_size > 0.0 {
            let steps = value / spec.tick_size;
            if (steps - steps.round()).abs() > 1e-6 {
                return Err(format!(
                    "modify: {label} {value} is off the tick grid {}",
                    spec.tick_size
                ));
            }
        }
        Ok(())
    }

    /// A stop or take on the correct side of `reference` and outside the
    /// venue's minimum stop distance, naming the venue's own rule (70.20).
    fn check_level(
        &self,
        symbol: &str,
        side: Side,
        reference: f64,
        label: &str,
        level: f64,
    ) -> Result<(), String> {
        self.check_tick(symbol, label, level)?;
        let is_stop = label == "stop";
        let right_side = match (side, is_stop) {
            (Side::Buy, true) | (Side::Sell, false) => level < reference,
            (Side::Sell, true) | (Side::Buy, false) => level > reference,
        };
        if !right_side {
            return Err(format!(
                "modify: a {} {label} would sit on the wrong side of {reference}",
                match side {
                    Side::Buy => "buy",
                    Side::Sell => "sell",
                }
            ));
        }
        if let Some(spec) = self.exec_specs.get(symbol) {
            let distance = (reference - level).abs();
            if spec.min_stop > 0.0 && distance + 1e-12 < spec.min_stop {
                return Err(format!(
                    "modify: {label} is {distance} from {reference}, inside the venue minimum stop distance {}",
                    spec.min_stop
                ));
            }
        }
        Ok(())
    }
}

impl BrokerAdapter for PaperBroker {
    fn simulated(&self) -> bool {
        true
    }

    fn test_connection(&mut self) -> Result<(), String> {
        // Paper trading has nothing to authenticate against.
        Ok(())
    }

    fn capabilities(&self) -> Capabilities {
        self.capabilities
    }

    fn accounts(&self) -> Vec<Account> {
        vec![self.account.clone()]
    }

    fn balance(&self, account: &str) -> Option<Balance> {
        // Equity is the balance plus what the open positions are worth at the
        // last quote (52.1 measures drawdown from it), so it is computed, not
        // stored: a stale value would be a second source of truth.
        self.account_ok(account).then(|| {
            let equity = self.equity();
            let mut balance = self.balance.clone();
            balance.equity = equity;
            balance.margin_used = self.margin_used_now();
            balance.free_margin = equity - balance.margin_used;
            balance.unpriced = self.unpriced();
            balance
        })
    }

    fn positions(&self, account: &str) -> Vec<Position> {
        if self.account_ok(account) {
            self.positions.clone()
        } else {
            Vec::new()
        }
    }

    fn orders(&self, account: &str) -> Vec<Order> {
        if self.account_ok(account) {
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
        if !self.account_ok(account) {
            return Err(BrokerError::UnknownAccount);
        }
        if let Some(order_id) = self.seen.get(idempotency_key) {
            let order = self
                .orders
                .iter()
                .find(|order| &order.id == order_id)
                .ok_or(BrokerError::UnknownOrder)?;
            // The key names one intent: a retry of the same order replays the
            // acknowledgment, anything else is a different order reusing it.
            let same = order.symbol == intent.symbol
                && order.side == intent.side
                && order.kind == intent.kind
                && order.lots == intent.lots
                && order.price == intent.price
                && order.stop == intent.stop
                && order.take == intent.take;
            if !same {
                return Err(BrokerError::IdempotencyReuseMismatch);
            }
            return Ok(PlaceAck {
                order_id: order.id.clone(),
                status: order.status,
                filled_price: None,
                filled_lots: (order.status == OrderStatus::Filled).then_some(order.lots),
                position_id: None,
                warning: None,
                warning_reason: None,
            });
        }
        if let Some(pending) = self.unknown.get(idempotency_key) {
            if pending != intent {
                return Err(BrokerError::IdempotencyReuseMismatch);
            }
            return Err(BrokerError::UnknownOutcome(
                "an earlier attempt with this key was not answered".to_owned(),
            ));
        }
        if !intent.lots.is_finite() || intent.lots <= 0.0 {
            return Err(self.reject(idempotency_key, "lots must be positive"));
        }
        if intent.kind != OrderType::Market && intent.price.is_none() {
            return Err(self.reject(idempotency_key, "a working order needs a price"));
        }
        if let Err(reason) = self.check_spec(&intent.symbol, intent.lots) {
            return Err(self.reject(idempotency_key, reason));
        }
        if let Err(reason) = self.conversion(&intent.symbol) {
            return Err(self.reject(idempotency_key, reason));
        }
        // Margin is checked whenever leverage is set, even for a symbol with no
        // `ExecutionSpec`: the check used to be skipped there, so an unvalued
        // symbol could borrow without limit. Refusing by name beats a silent
        // pass. A buy is valued at the ask it pays and a sell at the bid; a
        // market order with no quote yet cannot be valued either, so it waits
        // nowhere and is refused.
        if let Err(reason) =
            self.check_margin(&intent.symbol, intent.lots, intent.side, intent.price)
        {
            return Err(self.reject(idempotency_key, reason));
        }

        let order_id = self.id("o");
        if std::mem::take(&mut self.force_unknown_next) {
            self.orders.push(Order {
                id: order_id,
                symbol: intent.symbol.clone(),
                side: intent.side,
                kind: intent.kind,
                lots: intent.lots,
                price: intent.price,
                stop: intent.stop,
                take: intent.take,
                status: OrderStatus::Unknown,
                created_at: self.now,
                filled_at: None,
                idempotency_key: idempotency_key.to_owned(),
            });
            self.unknown
                .insert(idempotency_key.to_owned(), intent.clone());
            return Err(BrokerError::UnknownOutcome(
                "the place request was sent and no answer arrived".to_owned(),
            ));
        }
        let order = Order {
            id: order_id.clone(),
            symbol: intent.symbol.clone(),
            side: intent.side,
            kind: intent.kind,
            lots: intent.lots,
            price: intent.price,
            stop: intent.stop,
            take: intent.take,
            status: OrderStatus::Working,
            created_at: self.now,
            filled_at: None,
            idempotency_key: idempotency_key.to_owned(),
        };

        let immediate = self.fill_price(&order);
        if let Some(price) = immediate {
            // Push it as working and let `fill` own the transition, so the
            // fill event and the position come from one code path.
            self.orders.push(order);
            self.seen
                .insert(idempotency_key.to_owned(), order_id.clone());
            self.fill(&order_id, price);
            return Ok(PlaceAck {
                order_id,
                status: OrderStatus::Filled,
                filled_price: Some(price),
                filled_lots: Some(intent.lots),
                position_id: None,
                warning: None,
                warning_reason: None,
            });
        }

        self.orders.push(order);
        self.seen
            .insert(idempotency_key.to_owned(), order_id.clone());
        Ok(PlaceAck {
            order_id,
            status: OrderStatus::Working,
            filled_price: None,
            filled_lots: None,
            position_id: None,
            warning: None,
            warning_reason: None,
        })
    }

    fn modify(&mut self, account: &str, id: &str, patch: &OrderPatch) -> Result<(), BrokerError> {
        if !self.account_ok(account) {
            return Err(BrokerError::UnknownAccount);
        }
        if let Some(lots) = patch.lots {
            if !lots.is_finite() || lots <= 0.0 {
                return Err(self.reject(&format!("modify:{id}"), "lots must be positive"));
            }
        }
        let order_index = self
            .orders
            .iter()
            .position(|order| order.id == id && order.status == OrderStatus::Working);
        if let Some(index) = order_index {
            let (symbol, side, old_lots, old_price, old_stop, old_take) = {
                let order = &self.orders[index];
                (
                    order.symbol.clone(),
                    order.side,
                    order.lots,
                    order.price,
                    order.stop,
                    order.take,
                )
            };
            if let Some(lots) = patch.lots {
                if let Err(reason) = self.check_spec(&symbol, lots) {
                    return Err(self.reject(&format!("modify:{id}"), reason));
                }
            }
            if let Some(price) = patch.price {
                if let Err(reason) = self.check_tick(&symbol, "price", price) {
                    return Err(self.reject(&format!("modify:{id}"), reason));
                }
            }
            let reference = patch.price.or(old_price);
            let effective_stop = if patch.clear_stop {
                None
            } else {
                patch.stop.or(old_stop)
            };
            let effective_take = if patch.clear_take {
                None
            } else {
                patch.take.or(old_take)
            };
            // A price move must re-check the levels already on the order, not
            // only the ones in this patch (reviewer finding on 70.20).
            let levels = if patch.price.is_some() {
                [("stop", effective_stop), ("take", effective_take)]
            } else {
                [("stop", patch.stop), ("take", patch.take)]
            };
            for (label, level) in levels {
                if let Some(level) = level {
                    let Some(reference) = reference else {
                        return Err(
                            self.reject(&format!("modify:{id}"), "a working order has no price")
                        );
                    };
                    if let Err(reason) = self.check_level(&symbol, side, reference, label, level) {
                        return Err(self.reject(&format!("modify:{id}"), reason));
                    }
                }
            }
            if let Some(price) = patch.price {
                if let Err(reason) =
                    self.check_margin(&symbol, patch.lots.unwrap_or(old_lots), side, Some(price))
                {
                    return Err(self.reject(&format!("modify:{id}"), reason));
                }
            } else if patch.lots.is_some() {
                if let Err(reason) =
                    self.check_margin(&symbol, patch.lots.unwrap_or(old_lots), side, old_price)
                {
                    return Err(self.reject(&format!("modify:{id}"), reason));
                }
            }
            let order = &mut self.orders[index];
            if let Some(price) = patch.price {
                order.price = Some(price);
            }
            if patch.clear_stop {
                order.stop = None;
            } else if patch.stop.is_some() {
                order.stop = patch.stop;
            }
            if patch.clear_take {
                order.take = None;
            } else if patch.take.is_some() {
                order.take = patch.take;
            }
            if let Some(lots) = patch.lots {
                order.lots = lots;
            }
            return Ok(());
        }
        if let Some(index) = self.positions.iter().position(|position| position.id == id) {
            if patch.price.is_some() || patch.lots.is_some() {
                return Err(self.reject(
                    &format!("modify:{id}"),
                    "a position cannot change its price or lots; only its stop and take",
                ));
            }
            let (symbol, side, entry) = {
                let position = &self.positions[index];
                (position.symbol.clone(), position.side, position.entry)
            };
            // A long's stop may trail above its entry once the trade is in
            // profit, so a position's levels are judged against the close-side
            // market quote, not the entry (70.20).
            let reference = self
                .costed_quote(&symbol)
                .map(|(bid, ask)| match side {
                    Side::Buy => bid,
                    Side::Sell => ask,
                })
                .unwrap_or(entry);
            for (label, level) in [("stop", patch.stop), ("take", patch.take)] {
                if let Some(level) = level {
                    if let Err(reason) = self.check_level(&symbol, side, reference, label, level) {
                        return Err(self.reject(&format!("modify:{id}"), reason));
                    }
                }
            }
            let position = &mut self.positions[index];
            if patch.clear_stop {
                position.stop = None;
            } else if patch.stop.is_some() {
                position.stop = patch.stop;
            }
            if patch.clear_take {
                position.take = None;
            } else if patch.take.is_some() {
                position.take = patch.take;
            }
            return Ok(());
        }
        Err(BrokerError::UnknownOrder)
    }

    fn cancel(&mut self, account: &str, id: &str) -> Result<(), BrokerError> {
        if !self.account_ok(account) {
            return Err(BrokerError::UnknownAccount);
        }
        let Some(order) = self
            .orders
            .iter_mut()
            .find(|order| order.id == id && order.status == OrderStatus::Working)
        else {
            return Err(self.reject(&format!("cancel:{id}"), "no working order with this id"));
        };
        order.status = OrderStatus::Cancelled;
        self.events.push(BrokerEvent::Cancelled {
            order_id: id.to_owned(),
            ts: self.now,
        });
        Ok(())
    }

    fn close(&mut self, account: &str, part: &PartClose) -> Result<(), BrokerError> {
        if !self.account_ok(account) {
            return Err(BrokerError::UnknownAccount);
        }
        let Some(index) = self
            .positions
            .iter()
            .position(|position| position.id == part.position_id)
        else {
            return Err(BrokerError::UnknownOrder);
        };
        let (side, symbol, open, entry, opened_at) = {
            let position = &self.positions[index];
            (
                position.side,
                position.symbol.clone(),
                position.lots,
                position.entry,
                position.opened_at,
            )
        };
        if !part.lots.is_finite() || part.lots <= 0.0 {
            self.events.push(BrokerEvent::Rejected {
                idempotency_key: format!("close:{}", part.position_id),
                reason: "`lots` must be positive".to_owned(),
                ts: self.now,
            });
            return Err(BrokerError::Rejected("`lots` must be positive".to_owned()));
        }
        if part.lots > open + 1e-9 {
            // A refusal is still an event: the UI shows it, the book is intact.
            self.events.push(BrokerEvent::Rejected {
                idempotency_key: format!("close:{}", part.position_id),
                reason: "the close is larger than the position".to_owned(),
                ts: self.now,
            });
            return Err(BrokerError::TooLarge);
        }
        if let Err(reason) = self.conversion(&symbol) {
            self.events.push(BrokerEvent::Rejected {
                idempotency_key: format!("close:{}", part.position_id),
                reason: reason.clone(),
                ts: self.now,
            });
            return Err(BrokerError::Rejected(reason));
        }
        let (bid, ask) = self.costed_quote(&symbol).unwrap_or((entry, entry));
        let price = self.costs.slip(
            side.opposite(),
            side.close_price(bid, ask),
            self.pip_of(&symbol),
        );
        let lots = part.lots.min(open);
        let position_id = part.position_id.clone();
        self.positions[index].lots -= lots;
        let reason = if self.positions[index].lots <= 1e-9 {
            self.positions.remove(index);
            CloseReason::Full
        } else {
            CloseReason::Partial
        };
        let gross = self.deal_gross(&symbol, side, entry, price, lots);
        let profile = self.swap_profile(&symbol);
        let swap_fallback = !self.has_swap_profile(&symbol);
        let swap = self.costs.swap(profile, side, opened_at, self.now, lots);
        self.book(Deal {
            position_id: position_id.clone(),
            symbol,
            ts: self.now,
            kind: if reason == CloseReason::Full {
                FillKind::Exit
            } else {
                FillKind::Partial
            },
            side: side.opposite(),
            price,
            lots,
            gross,
            commission: self.costs.commission(lots),
            swap,
            swap_fallback,
            costs_unknown: false,
        });
        self.events.push(BrokerEvent::Closed {
            position_id,
            price,
            lots,
            reason,
            gross,
            commission: self.costs.commission(lots),
            swap,
            costs_unknown: false,
            ts: self.now,
        });
        Ok(())
    }

    fn events(&mut self) -> Vec<BrokerEvent> {
        std::mem::take(&mut self.events)
    }

    fn deals(&self, account: &str, since: i64) -> Vec<Deal> {
        if !self.account_ok(account) {
            return Vec::new();
        }
        self.deals
            .iter()
            .filter(|deal| deal.ts >= since)
            .cloned()
            .collect()
    }

    fn resolve_unknown(
        &mut self,
        account: &str,
        client_order_id: &str,
        resolution: UnknownResolution,
    ) -> Result<(), BrokerError> {
        if !self.account_ok(account) {
            return Err(BrokerError::UnknownAccount);
        }
        let key = client_order_id.trim();
        let Some(_intent) = self.unknown.get(key).cloned() else {
            return Err(BrokerError::Rejected(format!(
                "no unknown order with client id {key}"
            )));
        };
        let Some(index) = self
            .orders
            .iter()
            .position(|order| order.idempotency_key == key && order.status == OrderStatus::Unknown)
        else {
            return Err(BrokerError::UnknownOrder);
        };
        match resolution {
            UnknownResolution::NotDelivered => {
                self.unknown.remove(key);
                self.orders.remove(index);
                Ok(())
            }
            UnknownResolution::Adopted => {
                let order = self.orders[index].clone();
                self.orders[index].status = OrderStatus::Working;
                self.unknown.remove(key);
                self.seen.insert(key.to_owned(), order.id.clone());
                if let Some(price) = self.market_price(order.side, &order.symbol) {
                    if order.kind == OrderType::Market {
                        self.fill(&order.id, price);
                    }
                }
                Ok(())
            }
        }
    }

    fn on_tick(&mut self, symbol: &str, bid: f64, ask: f64) {
        self.on_tick_at(symbol, bid, ask, self.now);
    }
}

impl PaperBroker {
    /// A quote at its own timestamp (70.20). `on_tick` stamps the broker's
    /// clock; the converter feed passes the tick's own time, which can be
    /// older than the broker's.
    pub fn on_tick_at(&mut self, symbol: &str, bid: f64, ask: f64, ts: i64) {
        self.quotes.insert(symbol.to_owned(), (bid, ask));
        self.quote_times.insert(symbol.to_owned(), ts);
        let ready: Vec<(String, f64)> = self
            .orders
            .iter()
            .filter(|order| order.status == OrderStatus::Working)
            .filter_map(|order| {
                self.fill_price(order)
                    .map(|price| (order.id.clone(), price))
            })
            .collect();
        for (order_id, price) in ready {
            self.fill(&order_id, price);
        }
        self.check_protective();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct FixtureSpec {
        tick_size: f64,
        tick_value: f64,
        contract_size: f64,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct CloseExpect {
        at: i64,
        lots: f64,
        bid: f64,
        ask: f64,
        /// The gross and the net of the closing deal, before and after the
        /// commission and the swap of that same deal.
        gross: f64,
        net: f64,
        balance: f64,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct CostCase {
        name: String,
        symbol: String,
        bid: f64,
        ask: f64,
        lots: f64,
        costs: CostModel,
        /// The side the case opens; a buy unless it says otherwise.
        side: Option<Side>,
        /// The journal spec, when the case has a price result to value.
        spec: Option<FixtureSpec>,
        fill: f64,
        /// The other side of the same quote, when the case pins both.
        sell_fill: Option<f64>,
        balance_after_open: f64,
        open_at: Option<i64>,
        /// Every close assertion in one block: a case that pins a close cannot
        /// lose one field and still pass.
        close: Option<CloseExpect>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct MarginCase {
        symbol: String,
        balance: f64,
        leverage: f64,
        bid: f64,
        ask: f64,
        spec: MarginSpec,
        buy: MarginOrder,
        sell: MarginOrder,
        open: MarginOpen,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct MarginSpec {
        tick_size: f64,
        tick_value: f64,
        contract_size: f64,
        lot_step: f64,
        min_lot: f64,
        max_lot: f64,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct MarginOrder {
        lots: f64,
        one_step_more: f64,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct MarginOpen {
        first_lots: f64,
        next_lots: f64,
        fits_lots: f64,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct GapCase {
        symbol: String,
        bid: f64,
        ask: f64,
        lots: f64,
        stop: f64,
        gap_bid: f64,
        gap_ask: f64,
        expect_price: f64,
        expect_gross: f64,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ConversionCase {
        symbol: String,
        tick_size: f64,
        tick_value: f64,
        contract_size: f64,
        rate: f64,
        lots: f64,
        entry_bid: f64,
        entry_ask: f64,
        exit_bid: f64,
        exit_ask: f64,
        expect_gross: f64,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ExecutionFixture {
        note: String,
        cost_cases: Vec<CostCase>,
        margin: MarginCase,
        gap: GapCase,
        conversion: ConversionCase,
    }

    fn execution_fixture() -> ExecutionFixture {
        let raw = include_str!("../../../fixtures/execution/cases.json");
        serde_json::from_str(raw).expect("execution fixtures parse")
    }

    fn buy(
        broker: &mut PaperBroker,
        symbol: &str,
        lots: f64,
        stop: Option<f64>,
        key: &str,
    ) -> PlaceAck {
        broker
            .place(
                "demo",
                &OrderIntent {
                    symbol: symbol.into(),
                    side: Side::Buy,
                    kind: OrderType::Market,
                    lots,
                    price: None,
                    stop,
                    take: None,
                },
                key,
            )
            .expect("order")
    }

    /// Place a market order of `side` and return the ack.
    fn sell(broker: &mut PaperBroker, symbol: &str, lots: f64, key: &str) -> PlaceAck {
        broker
            .place(
                "demo",
                &OrderIntent {
                    symbol: symbol.into(),
                    side: Side::Sell,
                    kind: OrderType::Market,
                    lots,
                    price: None,
                    stop: None,
                    take: None,
                },
                key,
            )
            .expect("order")
    }

    fn symbol_spec(spec: &FixtureSpec) -> SymbolSpec {
        SymbolSpec {
            tick_size: spec.tick_size,
            tick_value: spec.tick_value,
            contract_size: spec.contract_size,
            swap: None,
        }
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct SwapFixture {
        note: String,
        spec: FixtureSpec,
        costs: CostModel,
        balance: f64,
        lots: f64,
        cases: Vec<SwapCase>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct SwapCase {
        name: String,
        symbol: String,
        class: String,
        /// The venue category the 56.4a anchor is read from.
        category: String,
        /// The wire name of the 56.4a anchor, so the fixture pins it too.
        anchor: String,
        triple_day: TripleDay,
        weekend_nights: bool,
        side: Side,
        open_at: i64,
        close_at: i64,
        nights: f64,
        expect_swap: f64,
        expect_balance: f64,
        /// The spec carries no profile: the forex default must be charged and
        /// the named note recorded.
        #[serde(default)]
        fallback: bool,
    }

    fn swap_fixture() -> SwapFixture {
        serde_json::from_str(include_str!("../../../fixtures/execution/swap.json"))
            .expect("the swap fixture")
    }

    /// ROADMAP 56.15: each symbol class charges its own rollover profile — a
    /// Wednesday triple for forex, a Friday one for an index, every calendar
    /// day and no triple for crypto — across a New York DST change too, and a
    /// spec without a profile falls back to forex and records the note.
    #[test]
    fn every_class_charges_its_own_rollover_profile() {
        let fixture = swap_fixture();
        assert!(fixture.note.contains("56.15"), "{}", fixture.note);
        for case in fixture.cases {
            let profile = SwapProfile::for_symbol(&case.category, None, Some(&case.class));
            assert_eq!(
                profile.rollover_anchor,
                crate::stepper::Anchor::parse(&case.anchor).expect("a known anchor"),
                "{}: anchor",
                case.name
            );
            assert_eq!(profile.triple_day, case.triple_day, "{}: triple", case.name);
            assert_eq!(
                profile.weekend_nights, case.weekend_nights,
                "{}: weekend",
                case.name
            );
            let mut broker = PaperBroker::hedging("demo", "Demo", fixture.balance);
            broker.set_costs(fixture.costs.clone());
            let mut spec = symbol_spec(&fixture.spec);
            if !case.fallback {
                spec.swap = Some(profile);
            }
            broker.set_symbol_spec(&case.symbol, spec);
            broker.set_time(case.open_at);
            broker.on_tick(&case.symbol, 1.1, 1.1002);
            match case.side {
                Side::Buy => {
                    buy(&mut broker, &case.symbol, fixture.lots, None, "open");
                }
                Side::Sell => {
                    sell(&mut broker, &case.symbol, fixture.lots, "open");
                }
            }
            broker.set_time(case.close_at);
            // A quote that closes at the same price the position opened at, so
            // the balance moves by the swap alone.
            match case.side {
                Side::Buy => broker.on_tick(&case.symbol, 1.1002, 1.1004),
                Side::Sell => broker.on_tick(&case.symbol, 1.098, 1.1),
            }
            let id = broker.positions("demo")[0].id.clone();
            broker
                .close(
                    "demo",
                    &PartClose {
                        position_id: id,
                        lots: fixture.lots,
                    },
                )
                .expect("close");
            let deal = broker.deals("demo", 0).pop().expect("exit deal");
            let rate = match case.side {
                Side::Buy => fixture.costs.swap_long,
                Side::Sell => fixture.costs.swap_short,
            };
            // The fixture's own two hand numbers must agree, then the code
            // must agree with them; the second is the assertion that bites.
            assert!(
                (case.expect_swap - rate * fixture.lots * case.nights).abs() < 1e-9,
                "{}: the fixture's nights and swap disagree",
                case.name
            );
            assert!(
                (deal.swap - case.expect_swap).abs() < 1e-6,
                "{}: swap {} != {}",
                case.name,
                deal.swap,
                case.expect_swap
            );
            let balance = broker.balance("demo").expect("balance").balance;
            assert!(
                (balance - case.expect_balance).abs() < 1e-6,
                "{}: balance {balance} != {}",
                case.name,
                case.expect_balance
            );
            assert_eq!(
                deal.swap_fallback, case.fallback,
                "{}: the deal names the fallback",
                case.name
            );
            if case.fallback {
                assert!(
                    !broker.has_swap_profile(&case.symbol),
                    "{}: the close owes the named note",
                    case.name
                );
            } else {
                assert!(
                    broker.has_swap_profile(&case.symbol),
                    "{}: the spec carries its own profile",
                    case.name
                );
            }
        }
    }

    /// ROADMAP 56.15: the profile takes its anchor from the symbol category
    /// (56.4a) and its triple day and weekend rule from the cost class, so an
    /// index is financed on the same calendar its candles are bucketed on.
    #[test]
    fn a_profile_takes_its_anchor_from_the_symbol_category() {
        use crate::stepper::Anchor;
        let index = SwapProfile::for_symbol("INDICES", Some("oanda"), Some("index"));
        assert_eq!(index.rollover_anchor, Anchor::CalendarDay);
        assert_eq!(index.triple_day, TripleDay::Friday);
        let futures = SwapProfile::for_symbol("FUTURES", Some("oanda"), None);
        assert_eq!(futures.rollover_anchor, Anchor::FuturesDay);
        assert_eq!(futures.triple_day, TripleDay::Friday);
        assert_eq!(
            SwapProfile::for_symbol("METALS", Some("oanda"), Some("metal")),
            SwapProfile::FOREX
        );
        assert_eq!(
            SwapProfile::for_symbol("CRYPTO", Some("binance"), Some("crypto")),
            SwapProfile::CRYPTO
        );
    }

    /// ROADMAP 56.6 and its 56.14 leftovers: spread, commission, slippage and
    /// swap each move the balance by exactly the hand-computed amount of the
    /// fixture, on the quote of the fixture rather than on a lucky one.
    #[test]
    fn each_cost_changes_the_result_by_the_hand_computed_amount() {
        let fixture = execution_fixture();
        assert!(fixture.note.contains("56.14"), "{}", fixture.note);
        for case in fixture.cost_cases {
            assert!(case.name.len() > 20, "{}", case.name);
            let mut broker = PaperBroker::hedging("demo", "Demo", 10_000.0);
            if let Some(spec) = &case.spec {
                broker.set_symbol_spec(&case.symbol, symbol_spec(spec));
            }
            broker.set_costs(case.costs.clone());
            if let Some(at) = case.open_at {
                broker.set_time(at);
            }
            broker.on_tick(&case.symbol, case.bid, case.ask);
            let ack = match case.side {
                Some(Side::Sell) => sell(&mut broker, &case.symbol, case.lots, &case.name),
                _ => buy(&mut broker, &case.symbol, case.lots, None, &case.name),
            };
            assert!(
                (ack.filled_price.expect("filled") - case.fill).abs() < 1e-9,
                "{}: fill {:?} != {}",
                case.name,
                ack.filled_price,
                case.fill
            );
            // A fixed spread costs one half a side whatever the quote says, so
            // the same fixture pins both fills around its own mid.
            let opened = broker.balance("demo").expect("balance").balance;
            assert!(
                (opened - case.balance_after_open).abs() < 1e-6,
                "{}: balance after open {opened} != {}",
                case.name,
                case.balance_after_open
            );
            if let Some(want) = case.sell_fill {
                let ack = sell(&mut broker, &case.symbol, case.lots, "the other side");
                assert!(
                    (ack.filled_price.expect("filled") - want).abs() < 1e-9,
                    "{}: sell fill {:?} != {want}",
                    case.name,
                    ack.filled_price
                );
            }
            let Some(close) = case.close else {
                continue;
            };
            broker.set_time(close.at);
            broker.on_tick(&case.symbol, close.bid, close.ask);
            let id = broker.positions("demo")[0].id.clone();
            broker
                .close(
                    "demo",
                    &PartClose {
                        position_id: id,
                        lots: close.lots,
                    },
                )
                .expect("close");
            let deal = broker.deals("demo", 0).pop().expect("exit deal");
            assert!(
                (deal.gross.expect("gross") - close.gross).abs() < 1e-6,
                "{}: gross {:?} != {}",
                case.name,
                deal.gross,
                close.gross
            );
            assert!(
                (deal.swap - (close.gross - close.net - deal.commission)).abs() < 1e-6,
                "{}: swap {} != {}",
                case.name,
                deal.swap,
                close.gross - close.net - deal.commission
            );
            let closed = broker.balance("demo").expect("balance").balance;
            assert!(
                (closed - close.balance).abs() < 1e-6,
                "{}: balance after close {closed} != {}",
                case.name,
                close.balance
            );
        }
    }

    fn margin_broker(case: &MarginCase) -> PaperBroker {
        let mut broker = PaperBroker::hedging("demo", "Demo", case.balance);
        broker.set_leverage(case.leverage);
        broker.set_execution_spec(
            &case.symbol,
            ExecutionSpec {
                tick_size: case.spec.tick_size,
                tick_value: case.spec.tick_value,
                contract_size: case.spec.contract_size,
                lot_step: case.spec.lot_step,
                min_lot: case.spec.min_lot,
                max_lot: case.spec.max_lot,
                min_stop: 0.0,
            },
        );
        broker.on_tick(&case.symbol, case.bid, case.ask);
        broker
    }

    /// 56.14 (5): a buy is valued at the ask, a sell at the bid, and the
    /// boundary is the point of the fixture — exactly enough passes, one lot
    /// step more refuses.
    #[test]
    fn margin_is_checked_at_the_ask_for_a_buy_and_the_bid_for_a_sell() {
        let case = execution_fixture().margin;

        let mut broker = margin_broker(&case);
        assert_eq!(
            buy(&mut broker, &case.symbol, case.buy.lots, None, "buy").status,
            OrderStatus::Filled
        );

        let mut broker = margin_broker(&case);
        let error = broker
            .place(
                "demo",
                &OrderIntent {
                    symbol: case.symbol.clone(),
                    side: Side::Buy,
                    kind: OrderType::Market,
                    lots: case.buy.one_step_more,
                    price: None,
                    stop: None,
                    take: None,
                },
                "buy-over",
            )
            .expect_err("over the buy margin");
        assert!(
            matches!(error, BrokerError::Rejected(ref reason) if reason.contains("margin")),
            "{error:?}"
        );

        // The sell at the bid needs exactly the balance: the boundary passes.
        let mut broker = margin_broker(&case);
        assert_eq!(
            sell(&mut broker, &case.symbol, case.sell.lots, "sell").status,
            OrderStatus::Filled
        );

        let mut broker = margin_broker(&case);
        let error = broker
            .place(
                "demo",
                &OrderIntent {
                    symbol: case.symbol.clone(),
                    side: Side::Sell,
                    kind: OrderType::Market,
                    lots: case.sell.one_step_more,
                    price: None,
                    stop: None,
                    take: None,
                },
                "sell-over",
            )
            .expect_err("over the sell margin");
        assert!(
            matches!(error, BrokerError::Rejected(ref reason) if reason.contains("margin")),
            "{error:?}"
        );
    }

    /// 56.14 (5): what one open position occupies is not free for the next
    /// order, and the lot that still fits passes.
    #[test]
    fn an_open_position_lowers_the_free_margin_for_the_next_order() {
        let case = execution_fixture().margin;
        let mut broker = margin_broker(&case);
        buy(
            &mut broker,
            &case.symbol,
            case.open.first_lots,
            None,
            "first",
        );
        let error = broker
            .place(
                "demo",
                &OrderIntent {
                    symbol: case.symbol.clone(),
                    side: Side::Buy,
                    kind: OrderType::Market,
                    lots: case.open.next_lots,
                    price: None,
                    stop: None,
                    take: None,
                },
                "second",
            )
            .expect_err("the first position used the margin");
        assert!(
            matches!(error, BrokerError::Rejected(ref reason) if reason.contains("margin")),
            "{error:?}"
        );
        assert_eq!(
            buy(&mut broker, &case.symbol, case.open.fits_lots, None, "fits").status,
            OrderStatus::Filled
        );
    }

    /// 56.14 (5): leverage without an `ExecutionSpec` is a named refusal, not
    /// a silent pass. The margin needs the contract size to mean anything.
    #[test]
    fn margin_without_an_execution_spec_is_refused_by_name() {
        let case = execution_fixture().margin;
        let mut broker = PaperBroker::hedging("demo", "Demo", case.balance);
        broker.set_leverage(case.leverage);
        broker.on_tick(&case.symbol, case.bid, case.ask);
        let error = broker
            .place("demo", &market(Side::Buy, 0.01), "no-spec")
            .expect_err("no spec to value the margin with");
        assert!(
            matches!(error, BrokerError::Rejected(ref reason) if reason.contains("execution spec")),
            "{error:?}"
        );
    }

    /// 56.14 (5): with leverage set, a market order that has no quote to value
    /// is refused rather than parked and filled later without a margin check.
    #[test]
    fn margin_without_a_quote_is_refused_by_name() {
        let mut broker = PaperBroker::hedging("demo", "Demo", 1_000.0);
        broker.set_leverage(10.0);
        broker.set_execution_spec(
            "EURUSD",
            ExecutionSpec {
                contract_size: 100_000.0,
                ..ExecutionSpec::default()
            },
        );
        let error = broker
            .place("demo", &market(Side::Buy, 0.01), "no-quote")
            .expect_err("no quote to value the margin with");
        assert!(
            matches!(error, BrokerError::Rejected(ref reason) if reason.contains("no quote")),
            "{error:?}"
        );
    }

    /// 56.14 (3): a cost model whose swap is a credit is accepted — the rate is
    /// not a cost and a broker's `swapShort` is often negative.
    #[test]
    fn a_negative_swap_rate_is_a_credit_and_not_a_bad_model() {
        assert!(CostModel {
            swap_short: -1.5,
            ..CostModel::default()
        }
        .check()
        .is_ok());
        assert!(CostModel {
            swap_long: -1.5,
            ..CostModel::default()
        }
        .check()
        .is_ok());
        assert!(CostModel {
            spread_pips: -1.0,
            ..CostModel::default()
        }
        .check()
        .is_err());
        assert!(CostModel {
            swap_long: f64::NAN,
            ..CostModel::default()
        }
        .check()
        .is_err());
    }

    /// 70.3: `CostModel.swap` is the switch that turns overnight financing
    /// off; the charge ignored it and applied `swap_long`/`swap_short` even
    /// when the model said no swap.
    #[test]
    fn the_swap_switch_turns_the_charge_off() {
        let opened = 1_717_000_000;
        let closed = opened + 3 * 86_400;
        let on = CostModel {
            swap: true,
            swap_long: 5.0,
            ..CostModel::default()
        };
        let off = CostModel {
            swap: false,
            ..on.clone()
        };
        assert!(on.swap(SwapProfile::FOREX, Side::Buy, opened, closed, 1.0) > 0.0);
        assert_eq!(
            off.swap(SwapProfile::FOREX, Side::Buy, opened, closed, 1.0),
            0.0
        );
    }

    /// A weekend gap fills a stop at the gap price, not at the stop level.
    #[test]
    fn a_weekend_gap_fills_the_stop_at_the_gap_price() {
        let gap = execution_fixture().gap;
        let mut broker = PaperBroker::hedging("demo", "Demo", 10_000.0);
        broker.set_symbol_spec(
            &gap.symbol,
            SymbolSpec {
                tick_size: 0.0001,
                tick_value: 10.0,
                contract_size: 100_000.0,
                swap: None,
            },
        );
        broker.on_tick(&gap.symbol, gap.bid, gap.ask);
        buy(&mut broker, &gap.symbol, gap.lots, Some(gap.stop), "gap");
        broker.on_tick(&gap.symbol, gap.gap_bid, gap.gap_ask);
        let closed = broker
            .events()
            .into_iter()
            .find_map(|event| match event {
                BrokerEvent::Closed { price, .. } => Some(price),
                _ => None,
            })
            .expect("a stop closed the position");
        assert!(
            (closed - gap.expect_price).abs() < 1e-9,
            "{closed} != {}",
            gap.expect_price
        );
        let deal = broker.deals("demo", 0).pop().expect("exit deal");
        assert!(
            (deal.gross.expect("gross") - gap.expect_gross).abs() < 1e-6,
            "{:?} != {}",
            deal.gross,
            gap.expect_gross
        );
    }

    /// EURGBP on a USD account converts its sterling gross through the cross
    /// rate at the trade's time.
    #[test]
    fn a_cross_account_converts_with_the_rate() {
        let case = execution_fixture().conversion;
        let mut broker = PaperBroker::hedging("demo", "Demo", 10_000.0);
        broker.set_symbol_spec(
            &case.symbol,
            SymbolSpec {
                tick_size: case.tick_size,
                tick_value: case.tick_value,
                contract_size: case.contract_size,
                swap: None,
            },
        );
        broker.set_conversion(&case.symbol, case.rate);
        broker.on_tick(&case.symbol, case.entry_bid, case.entry_ask);
        buy(&mut broker, &case.symbol, case.lots, None, "cross");
        broker.on_tick(&case.symbol, case.exit_bid, case.exit_ask);
        let id = broker.positions("demo")[0].id.clone();
        broker
            .close(
                "demo",
                &PartClose {
                    position_id: id,
                    lots: case.lots,
                },
            )
            .expect("close");
        let deal = broker.deals("demo", 0).pop().expect("exit deal");
        assert!(
            (deal.gross.expect("gross") - case.expect_gross).abs() < 1e-6,
            "{:?} != {}",
            deal.gross,
            case.expect_gross
        );
    }

    /// 70.16: the cross rate comes from the live converting pair, not a
    /// hard-coded 1.0 or a stored fixture. GBPUSD converts EURGBP for a USD
    /// account, and the inverse converts the other way.
    #[test]
    fn a_cross_rate_comes_from_the_live_converting_pair() {
        let mut broker = PaperBroker::hedging("demo", "Demo", 10_000.0);
        broker.set_symbol_spec(
            "EURGBP",
            SymbolSpec {
                tick_size: 0.0001,
                tick_value: 10.0,
                contract_size: 100_000.0,
                swap: None,
            },
        );
        broker.on_tick("EURGBP", 0.85, 0.8502);
        // No GBPUSD quote yet: a refusal that names the missing pair.
        let error = broker
            .place(
                "demo",
                &OrderIntent {
                    symbol: "EURGBP".into(),
                    side: Side::Buy,
                    kind: OrderType::Market,
                    lots: 1.0,
                    price: None,
                    stop: None,
                    take: None,
                },
                "no-converter",
            )
            .expect_err("no GBPUSD quote");
        assert!(
            matches!(error, BrokerError::Rejected(ref reason)
                if reason.contains("conversion") && reason.contains("GBPUSD")),
            "{error:?}"
        );
        broker.on_tick("GBPUSD", 1.25, 1.2502);
        assert!((broker.conversion("EURGBP").expect("direct") - 1.2501).abs() < 1e-9);
        broker.on_tick("EURGBP", 0.86, 0.8602);
        buy(&mut broker, "EURGBP", 1.0, None, "cross-live");
        // The position runs 98 ticks into profit before it is closed.
        broker.on_tick("EURGBP", 0.87, 0.8702);
        let id = broker.positions("demo")[0].id.clone();
        broker
            .close(
                "demo",
                &PartClose {
                    position_id: id,
                    lots: 1.0,
                },
            )
            .expect("close");
        let deal = broker.deals("demo", 0).pop().expect("exit deal");
        // 98 ticks x $10 x 1 lot = £980; at 1.2501 that is $1225.098, so
        // the cross rate is real and not a 1.0 stand-in.
        assert!((deal.gross.expect("gross") - 1_225.098).abs() < 1e-6);

        let mut inverse = PaperBroker::netting("gbp", "GBP", 10_000.0);
        inverse.set_currency("GBP");
        inverse.on_tick("GBPUSD", 1.25, 1.2502);
        // EURUSD's quote is USD; for a GBP account one USD is 1/1.2501 GBP.
        assert!((inverse.conversion("EURUSD").expect("inverse") - 1.0 / 1.2501).abs() < 1e-9);
    }

    /// 70.16: the venue's quote currency beats the ticker suffix, so `USOIL`
    /// and `NATGAS` quote in USD without inventing a pair.
    #[test]
    fn the_venues_quote_currency_is_used_before_the_suffix() {
        let mut broker = PaperBroker::hedging("demo", "Demo", 10_000.0);
        broker.set_quote_currency("USOIL", "USD");
        assert!(broker.conversion_pairs("USOIL").is_empty());
        assert_eq!(broker.conversion("USOIL").expect("account currency"), 1.0);
        // Without the venue's field the ticker cannot tell.
        assert!(broker.conversion("NATGAS").is_err());
        // A zero converter is missing data, not a free rate.
        broker.on_tick("GBPUSD", 0.0, 0.0);
        assert!(broker.conversion("EURGBP").is_err());
    }

    /// 70.16: a working order reserves margin, so a ladder cannot all fill on
    /// one tick with each rung passing the check alone.
    #[test]
    fn a_working_order_reserves_margin() {
        let mut broker = PaperBroker::hedging("demo", "Demo", 10_000.0);
        broker.set_leverage(10.0);
        broker.set_execution_spec(
            "EURUSD",
            ExecutionSpec {
                tick_size: 0.0001,
                tick_value: 10.0,
                contract_size: 100_000.0,
                lot_step: 0.01,
                min_lot: 0.01,
                max_lot: 100.0,
                min_stop: 0.0,
            },
        );
        broker.on_tick("EURUSD", 1.1, 1.1002);
        let rung = |lots: f64| OrderIntent {
            symbol: "EURUSD".into(),
            side: Side::Buy,
            kind: OrderType::Limit,
            lots,
            price: Some(1.09),
            stop: None,
            take: None,
        };
        broker
            .place("demo", &rung(0.5), "rung-1")
            .expect("first rung");
        // 0.5 lots at 1.09 is $5,450 of the $10,000; a second rung does not fit.
        let error = broker
            .place("demo", &rung(0.5), "rung-2")
            .expect_err("the first rung reserved the margin");
        assert!(
            matches!(error, BrokerError::Rejected(ref reason) if reason.contains("margin")),
            "{error:?}"
        );
    }

    /// 70.16: closing a netting position releases its margin instead of being
    /// charged as a new one, which would lock the trader in.
    #[test]
    fn netting_a_position_releases_its_margin() {
        let mut broker = PaperBroker::netting("demo", "Demo", 12_000.0);
        broker.set_leverage(10.0);
        broker.set_symbol_spec(
            "EURUSD",
            SymbolSpec {
                tick_size: 0.0001,
                tick_value: 10.0,
                contract_size: 100_000.0,
                swap: None,
            },
        );
        broker.set_execution_spec(
            "EURUSD",
            ExecutionSpec {
                tick_size: 0.0001,
                tick_value: 10.0,
                contract_size: 100_000.0,
                lot_step: 0.01,
                min_lot: 0.01,
                max_lot: 100.0,
                min_stop: 0.0,
            },
        );
        broker.on_tick("EURUSD", 1.1, 1.1002);
        buy(&mut broker, "EURUSD", 1.0, None, "open");
        // 1 lot uses $11,000 of $12,000; the closing sell must not need more.
        sell(&mut broker, "EURUSD", 1.0, "close");
        assert!(broker.positions("demo").is_empty());
    }

    /// 70.16: a position the mark cannot convert is named on the balance and
    /// blocks new risk; it is never booked flat as if the rate were 1.0.
    #[test]
    fn a_book_the_mark_cannot_convert_is_named() {
        let mut broker = PaperBroker::hedging("demo", "Demo", 20_000.0);
        broker.set_leverage(10.0);
        broker.set_symbol_spec(
            "EURGBP",
            SymbolSpec {
                tick_size: 0.0001,
                tick_value: 10.0,
                contract_size: 100_000.0,
                swap: None,
            },
        );
        broker.set_execution_spec(
            "EURUSD",
            ExecutionSpec {
                tick_size: 0.0001,
                tick_value: 10.0,
                contract_size: 100_000.0,
                lot_step: 0.01,
                min_lot: 0.01,
                max_lot: 100.0,
                min_stop: 0.0,
            },
        );
        broker.set_execution_spec(
            "EURGBP",
            ExecutionSpec {
                tick_size: 0.0001,
                tick_value: 10.0,
                contract_size: 100_000.0,
                lot_step: 0.01,
                min_lot: 0.01,
                max_lot: 100.0,
                min_stop: 0.0,
            },
        );
        broker.set_conversion("EURGBP", 1.25);
        broker.on_tick("EURGBP", 0.85, 0.8502);
        buy(&mut broker, "EURGBP", 1.0, None, "gbp");
        broker.on_tick("EURUSD", 1.1, 1.1002);
        // The test's own override was the only rate; the live pair is gone.
        broker.conversions.clear();
        let balance = broker.balance("demo").expect("balance");
        assert_eq!(balance.unpriced, vec!["EURGBP".to_owned()]);
        let error = broker
            .place("demo", &market(Side::Buy, 0.1), "new-risk")
            .expect_err("the book is not priced");
        assert!(
            matches!(error, BrokerError::Rejected(ref reason)
                if reason.contains("cannot convert EURGBP")),
            "{error:?}"
        );
    }

    /// 70.16: a stop the book cannot value stays open instead of closing at a
    /// zero P&L and still charging the costs.
    #[test]
    fn a_stop_waits_while_the_book_cannot_convert() {
        let mut broker = PaperBroker::hedging("demo", "Demo", 10_000.0);
        broker.set_symbol_spec(
            "EURGBP",
            SymbolSpec {
                tick_size: 0.0001,
                tick_value: 10.0,
                contract_size: 100_000.0,
                swap: None,
            },
        );
        broker.set_conversion("EURGBP", 1.25);
        broker.on_tick("EURGBP", 0.85, 0.8502);
        buy(&mut broker, "EURGBP", 1.0, Some(0.849), "stop");
        broker.conversions.clear();
        broker.on_tick("EURGBP", 0.84, 0.8402);
        assert_eq!(broker.positions("demo").len(), 1);
        assert!(
            !broker
                .events()
                .iter()
                .any(|event| matches!(event, BrokerEvent::Closed { .. })),
            "a stop with no conversion must not book a close"
        );
    }

    /// 70.16: a working order whose converter vanished stays working instead
    /// of filling at an unvalued rate.
    #[test]
    fn a_working_order_waits_for_its_converter() {
        let mut broker = PaperBroker::hedging("demo", "Demo", 10_000.0);
        broker.set_symbol_spec(
            "EURGBP",
            SymbolSpec {
                tick_size: 0.0001,
                tick_value: 10.0,
                contract_size: 100_000.0,
                swap: None,
            },
        );
        broker.set_conversion("EURGBP", 1.25);
        broker.on_tick("EURGBP", 0.85, 0.8502);
        broker
            .place(
                "demo",
                &OrderIntent {
                    symbol: "EURGBP".into(),
                    side: Side::Buy,
                    kind: OrderType::Limit,
                    lots: 1.0,
                    price: Some(0.84),
                    stop: None,
                    take: None,
                },
                "resting",
            )
            .expect("order");
        broker.conversions.clear();
        broker.on_tick("EURGBP", 0.835, 0.8352);
        assert!(broker.positions("demo").is_empty());
        assert_eq!(broker.orders("demo")[0].status, OrderStatus::Working);
    }

    /// 70.16 (finding 13): a take gapped through fills at its own limit, not
    /// at the price the gap printed.
    #[test]
    fn a_take_gapped_through_fills_at_its_limit() {
        let mut broker = PaperBroker::hedging("demo", "Demo", 10_000.0);
        broker.set_symbol_spec(
            "EURUSD",
            SymbolSpec {
                tick_size: 0.0001,
                tick_value: 10.0,
                contract_size: 100_000.0,
                swap: None,
            },
        );
        broker.on_tick("EURUSD", 1.1, 1.1002);
        broker
            .place(
                "demo",
                &OrderIntent {
                    symbol: "EURUSD".into(),
                    side: Side::Buy,
                    kind: OrderType::Market,
                    lots: 1.0,
                    price: None,
                    stop: None,
                    take: Some(1.105),
                },
                "take",
            )
            .expect("fill");
        broker.on_tick("EURUSD", 1.11, 1.1102);
        broker.on_tick("EURUSD", 1.11, 1.1102);
        let deal = broker.deals("demo", 0).pop().expect("exit deal");
        assert_eq!(deal.price, 1.105);
    }

    /// 70.16 (`modify`): a size off the venue grid is refused exactly like a
    /// `place`, and a position refuses a field it cannot hold.
    #[test]
    fn modify_gets_the_place_gate_and_refuses_unsupported_fields() {
        let mut broker = PaperBroker::hedging("demo", "Demo", 10_000.0);
        broker.set_execution_spec(
            "EURUSD",
            ExecutionSpec {
                tick_size: 0.0001,
                tick_value: 10.0,
                contract_size: 100_000.0,
                lot_step: 0.01,
                min_lot: 0.01,
                max_lot: 10.0,
                min_stop: 0.0,
            },
        );
        broker.on_tick("EURUSD", 1.1, 1.1002);
        let ack = broker
            .place(
                "demo",
                &OrderIntent {
                    symbol: "EURUSD".into(),
                    side: Side::Buy,
                    kind: OrderType::Limit,
                    lots: 1.0,
                    price: Some(1.09),
                    stop: None,
                    take: None,
                },
                "limit",
            )
            .expect("working order");
        let error = broker
            .modify(
                "demo",
                &ack.order_id,
                &OrderPatch {
                    lots: Some(1.005),
                    ..OrderPatch::default()
                },
            )
            .expect_err("off grid");
        assert!(
            matches!(error, BrokerError::Rejected(ref reason) if reason.contains("multiple")),
            "{error:?}"
        );
        broker
            .place(
                "demo",
                &OrderIntent {
                    symbol: "EURUSD".into(),
                    side: Side::Buy,
                    kind: OrderType::Market,
                    lots: 1.0,
                    price: None,
                    stop: None,
                    take: None,
                },
                "market",
            )
            .expect("filled");
        let position = broker.positions("demo")[0].id.clone();
        let error = broker
            .modify(
                "demo",
                &position,
                &OrderPatch {
                    lots: Some(0.5),
                    ..OrderPatch::default()
                },
            )
            .expect_err("position lots");
        assert!(
            matches!(error, BrokerError::Rejected(ref reason) if reason.contains("position")),
            "{error:?}"
        );
    }

    #[test]
    fn an_off_grid_lot_is_refused_by_symbol_spec() {
        let mut broker = PaperBroker::hedging("demo", "Demo", 10_000.0);
        broker.set_execution_spec(
            "EURUSD",
            ExecutionSpec {
                tick_size: 0.0001,
                tick_value: 10.0,
                contract_size: 100_000.0,
                lot_step: 0.01,
                min_lot: 0.01,
                max_lot: 10.0,
                min_stop: 0.0,
            },
        );
        broker.on_tick("EURUSD", 1.1, 1.1002);
        let error = broker
            .place(
                "demo",
                &OrderIntent {
                    symbol: "EURUSD".into(),
                    side: Side::Buy,
                    kind: OrderType::Market,
                    lots: 0.005,
                    price: None,
                    stop: None,
                    take: None,
                },
                "grid",
            )
            .expect_err("off grid");
        assert!(
            matches!(error, BrokerError::Rejected(ref reason) if reason.contains("symbol spec"))
        );
    }

    #[test]
    fn an_order_over_the_margin_is_refused() {
        let mut broker = PaperBroker::hedging("demo", "Demo", 1_000.0);
        broker.set_leverage(10.0);
        broker.set_execution_spec(
            "EURUSD",
            ExecutionSpec {
                contract_size: 100_000.0,
                lot_step: 0.01,
                min_lot: 0.01,
                max_lot: 100.0,
                ..ExecutionSpec::default()
            },
        );
        broker.on_tick("EURUSD", 1.1, 1.1002);
        let error = broker
            .place(
                "demo",
                &OrderIntent {
                    symbol: "EURUSD".into(),
                    side: Side::Buy,
                    kind: OrderType::Market,
                    lots: 1.0,
                    price: None,
                    stop: None,
                    take: None,
                },
                "margin",
            )
            .expect_err("no margin");
        assert!(matches!(error, BrokerError::Rejected(ref reason) if reason.contains("margin")));
    }

    #[test]
    fn a_buy_pays_the_ask_and_a_sell_hits_the_bid() {
        let mut broker = PaperBroker::hedging("demo", "Demo", 10_000.0);
        broker.on_tick("EURUSD", 1.1000, 1.1002);
        let buy = broker
            .place(
                "demo",
                &OrderIntent {
                    symbol: "EURUSD".into(),
                    side: Side::Buy,
                    kind: OrderType::Market,
                    lots: 1.0,
                    price: None,
                    stop: None,
                    take: None,
                },
                "b",
            )
            .unwrap();
        assert_eq!(buy.filled_price, Some(1.1002));
        let sell = broker
            .place(
                "demo",
                &OrderIntent {
                    symbol: "EURUSD".into(),
                    side: Side::Sell,
                    kind: OrderType::Market,
                    lots: 1.0,
                    price: None,
                    stop: None,
                    take: None,
                },
                "s",
            )
            .unwrap();
        assert_eq!(sell.filled_price, Some(1.1000));
    }

    /// 70.3: a reused idempotency key must name the same intent. The paper
    /// broker returned the first order's acknowledgment for any key it had
    /// seen, so a retry with another side or size reported success for an
    /// order that was never placed.
    #[test]
    fn a_reused_key_with_a_different_intent_is_refused() {
        let mut broker = PaperBroker::hedging("demo", "Demo", 10_000.0);
        broker.on_tick("EURUSD", 1.1000, 1.1002);
        let intent = |side: Side, lots: f64, price: Option<f64>| OrderIntent {
            symbol: "EURUSD".into(),
            side,
            kind: if price.is_some() {
                OrderType::Limit
            } else {
                OrderType::Market
            },
            lots,
            price,
            stop: None,
            take: None,
        };
        let first = broker
            .place("demo", &intent(Side::Buy, 1.0, None), "same")
            .expect("first");
        // The same intent again is the same order, not a second one.
        let again = broker
            .place("demo", &intent(Side::Buy, 1.0, None), "same")
            .expect("replay");
        assert_eq!(again.order_id, first.order_id);
        // Another side, size, kind or price on the same key is refused.
        for (case, other) in [
            ("side", intent(Side::Sell, 1.0, None)),
            ("size", intent(Side::Buy, 2.0, None)),
            ("price", intent(Side::Buy, 1.0, Some(1.2))),
        ] {
            let error = broker.place("demo", &other, "same").expect_err(case);
            assert_eq!(error, BrokerError::IdempotencyReuseMismatch, "{case}");
        }
    }

    #[test]
    fn a_market_order_before_the_first_tick_waits_for_one() {
        let mut broker = PaperBroker::netting("demo", "Demo", 10_000.0);
        let ack = broker
            .place(
                "demo",
                &OrderIntent {
                    symbol: "EURUSD".into(),
                    side: Side::Buy,
                    kind: OrderType::Market,
                    lots: 1.0,
                    price: None,
                    stop: None,
                    take: None,
                },
                "wait",
            )
            .unwrap();
        assert_eq!(ack.status, OrderStatus::Working);
        broker.on_tick("EURUSD", 1.1, 1.1001);
        assert_eq!(broker.positions("demo")[0].entry, 1.1001);
        assert!(broker
            .events()
            .iter()
            .any(|event| matches!(event, BrokerEvent::Filled { .. })));
    }

    #[test]
    fn state_round_trips_through_json() {
        let mut broker = PaperBroker::netting("demo", "Demo", 10_000.0);
        broker.on_tick("EURUSD", 1.1, 1.1001);
        broker
            .place(
                "demo",
                &OrderIntent {
                    symbol: "EURUSD".into(),
                    side: Side::Buy,
                    kind: OrderType::Market,
                    lots: 0.5,
                    price: None,
                    stop: None,
                    take: None,
                },
                "persist",
            )
            .unwrap();
        let json = serde_json::to_string(&broker).unwrap();
        let mut restored: PaperBroker = serde_json::from_str(&json).unwrap();
        assert_eq!(restored.positions("demo").len(), 1);
        // The idempotency table survived: a replay still does not duplicate.
        let replay = restored
            .place(
                "demo",
                &OrderIntent {
                    symbol: "EURUSD".into(),
                    side: Side::Buy,
                    kind: OrderType::Market,
                    lots: 0.5,
                    price: None,
                    stop: None,
                    take: None,
                },
                "persist",
            )
            .unwrap();
        assert_eq!(replay.order_id, "o1");
        assert_eq!(restored.positions("demo")[0].lots, 0.5);
    }

    #[test]
    fn a_stop_hit_closes_the_position_once() {
        let mut broker = PaperBroker::hedging("demo", "Demo", 10_000.0);
        broker.set_currency("EUR");
        broker.on_tick("EURUSD", 1.1, 1.1001);
        broker
            .place(
                "demo",
                &OrderIntent {
                    symbol: "EURUSD".into(),
                    side: Side::Buy,
                    kind: OrderType::Market,
                    lots: 1.0,
                    price: None,
                    stop: Some(1.095),
                    take: None,
                },
                "stop",
            )
            .unwrap();
        assert!(broker
            .events()
            .iter()
            .any(|event| matches!(event, BrokerEvent::Filled { .. })));
        // Above the stop: still open, no event.
        broker.on_tick("EURUSD", 1.097, 1.0972);
        assert!(broker.positions("demo").len() == 1);
        assert!(broker.events().is_empty());
        // Through the stop: one Closed, one deal, and the position is gone.
        broker.on_tick("EURUSD", 1.094, 1.0942);
        let events = broker.events();
        assert_eq!(events.len(), 1);
        assert!(matches!(
            events[0],
            BrokerEvent::Closed {
                reason: CloseReason::Full,
                ..
            }
        ));
        assert!(broker.positions("demo").is_empty());
        assert_eq!(broker.deals("demo", 0).last().unwrap().kind, FillKind::Exit);
        assert_eq!(broker.accounts()[0].currency, "EUR");
    }

    #[test]
    fn a_netting_sell_beyond_the_position_flips_it() {
        let mut broker = PaperBroker::netting("demo", "Demo", 10_000.0);
        broker.on_tick("EURUSD", 1.1, 1.1001);
        let intent = |side: Side, lots: f64| OrderIntent {
            symbol: "EURUSD".into(),
            side,
            kind: OrderType::Market,
            lots,
            price: None,
            stop: None,
            take: None,
        };
        broker.place("demo", &intent(Side::Buy, 1.0), "a").unwrap();
        broker.place("demo", &intent(Side::Sell, 1.5), "b").unwrap();
        let positions = broker.positions("demo");
        assert_eq!(positions.len(), 1);
        assert_eq!(positions[0].side, Side::Sell);
        assert_eq!(positions[0].lots, 0.5);
    }

    /// 70.16 (finding 16): a netting flip books the closed part's commission
    /// on the `Closed` event and the remainder's on the new position, so no
    /// execution pays commission against the old id.
    #[test]
    fn a_netting_flip_splits_the_commission_across_the_two_positions() {
        let mut broker = PaperBroker::netting("demo", "Demo", 10_000.0);
        spec(&mut broker);
        broker.set_costs(CostModel {
            commission_per_lot: 7.0,
            ..CostModel::default()
        });
        broker.on_tick("EURUSD", 1.1, 1.1001);
        let intent = |side: Side, lots: f64| OrderIntent {
            symbol: "EURUSD".into(),
            side,
            kind: OrderType::Market,
            lots,
            price: None,
            stop: None,
            take: None,
        };
        broker.place("demo", &intent(Side::Buy, 1.0), "a").unwrap();
        let old = broker.positions("demo")[0].id.clone();
        broker.place("demo", &intent(Side::Sell, 1.5), "b").unwrap();
        let new = broker.positions("demo")[0].id.clone();
        assert_ne!(new, old);

        let fills: Vec<(String, f64, f64)> = broker
            .events()
            .into_iter()
            .filter_map(|event| match event {
                BrokerEvent::Filled {
                    position_id: Some(id),
                    lots,
                    commission,
                    ..
                } => Some((id, lots, commission)),
                _ => None,
            })
            .collect();
        assert_eq!(
            fills,
            vec![(old.clone(), 1.0, 7.0), (new.clone(), 0.5, 3.5),]
        );
        let deal = broker
            .deals("demo", 0)
            .into_iter()
            .find(|deal| deal.kind == FillKind::Exit)
            .expect("the closed part");
        assert_eq!(deal.position_id, old);
        assert_eq!(deal.lots, 1.0);
        assert!((deal.commission - 7.0).abs() < 1e-9);
    }

    /// A one-lot EUR/USD spec: one tick (0.0001) is one unit of the account
    /// currency, so a pip of gross PnL reads as the number of pips.
    fn spec(broker: &mut PaperBroker) {
        broker.set_symbol_spec(
            "EURUSD",
            SymbolSpec {
                tick_size: 1e-4,
                tick_value: 1.0,
                contract_size: 100_000.0,
                swap: None,
            },
        );
    }

    fn market(side: Side, lots: f64) -> OrderIntent {
        OrderIntent {
            symbol: "EURUSD".into(),
            side,
            kind: OrderType::Market,
            lots,
            price: None,
            stop: None,
            take: None,
        }
    }

    #[test]
    fn a_spread_of_1_2_pips_costs_exactly_1_2_pips_on_the_round_trip() {
        let mut broker = PaperBroker::hedging("demo", "Demo", 1_000.0);
        spec(&mut broker);
        broker.set_costs(CostModel {
            spread_pips: 1.2,
            ..CostModel::default()
        });
        broker.on_tick("EURUSD", 1.1000, 1.1000);
        let ack = broker.place("demo", &market(Side::Buy, 1.0), "a").unwrap();
        // Half the spread on each side of the mid: 0.6 pip paid on entry,
        // 0.6 received less on exit.
        assert!(
            (ack.filled_price.unwrap() - 1.10006).abs() < 1e-9,
            "{:?}",
            ack.filled_price
        );
        let position = broker.positions("demo")[0].id.clone();
        broker
            .close(
                "demo",
                &PartClose {
                    position_id: position,
                    lots: 1.0,
                },
            )
            .unwrap();
        let gross: f64 = broker
            .deals("demo", 0)
            .iter()
            .map(|deal| deal.gross.unwrap_or_default())
            .sum();
        assert!((gross + 1.2).abs() < 1e-9, "gross {gross}");
    }

    /// 52.7: a real feed already has a spread, and the model's spread is the
    /// whole cost, not an extra one on top of the feed's.
    #[test]
    fn a_fixed_spread_is_applied_to_the_mid_of_a_real_feed() {
        let mut broker = PaperBroker::hedging("demo", "Demo", 1_000.0);
        spec(&mut broker);
        broker.set_costs(CostModel {
            spread_pips: 1.2,
            ..CostModel::default()
        });
        // OANDA-like: a 2-pip feed spread would make a venue-plus-model buy
        // fill at 1.10016 and the round trip cost 3.2 pips.
        broker.on_tick("EURUSD", 1.0999, 1.1001);
        let ack = broker.place("demo", &market(Side::Buy, 1.0), "m").unwrap();
        assert!(
            (ack.filled_price.unwrap() - 1.10006).abs() < 1e-9,
            "{:?}",
            ack.filled_price
        );
        let position = broker.positions("demo")[0].id.clone();
        broker
            .close(
                "demo",
                &PartClose {
                    position_id: position,
                    lots: 1.0,
                },
            )
            .unwrap();
        let gross: f64 = broker
            .deals("demo", 0)
            .iter()
            .map(|deal| deal.gross.unwrap_or_default())
            .sum();
        assert!((gross + 1.2).abs() < 1e-9, "gross {gross}");
    }

    #[test]
    fn equity_is_marked_at_the_costed_quote() {
        let mut broker = PaperBroker::hedging("demo", "Demo", 1_000.0);
        spec(&mut broker);
        broker.set_costs(CostModel {
            spread_pips: 1.2,
            ..CostModel::default()
        });
        broker.on_tick("EURUSD", 1.1000, 1.1000);
        broker.place("demo", &market(Side::Buy, 1.0), "e").unwrap();
        // Entry 1.10006; a close would hit the costed bid 1.09994: −1.2 pips.
        let equity = broker.balance("demo").expect("balance").equity;
        assert!((equity - 998.8).abs() < 1e-9, "{equity}");
    }

    #[test]
    fn a_take_fills_at_its_limit_and_never_worse() {
        let mut broker = PaperBroker::hedging("demo", "Demo", 1_000.0);
        spec(&mut broker);
        broker.set_costs(CostModel {
            spread_pips: 1.2,
            slippage_pips: 0.3,
            ..CostModel::default()
        });
        broker.on_tick("EURUSD", 1.1000, 1.1000);
        let mut buy = market(Side::Buy, 1.0);
        buy.take = Some(1.1010);
        broker.place("demo", &buy, "t").unwrap();
        // The costed bid 1.10101 reached the take; a take is a limit and fills
        // at its own level, so a gap through it cannot pay the trader more.
        broker.on_tick("EURUSD", 1.10107, 1.10107);
        let closed = broker
            .events()
            .into_iter()
            .find_map(|event| match event {
                BrokerEvent::Closed { price, .. } => Some(price),
                _ => None,
            })
            .expect("the take fired");
        assert!((closed - 1.1010).abs() < 1e-9, "{closed}");
    }

    #[test]
    fn an_archive_spread_uses_the_tick_and_not_the_model() {
        let mut broker = PaperBroker::hedging("demo", "Demo", 1_000.0);
        spec(&mut broker);
        broker.set_costs(CostModel {
            spread: "archive".to_owned(),
            spread_pips: 5.0,
            ..CostModel::default()
        });
        broker.on_tick("EURUSD", 1.0999, 1.1000);
        let ack = broker.place("demo", &market(Side::Buy, 0.1), "a").unwrap();
        // The archived bar's own spread, already in the quote.
        assert_eq!(ack.filled_price, Some(1.1000));
    }

    #[test]
    fn a_jpy_pair_charges_its_spread_in_its_own_pips() {
        let mut broker = PaperBroker::hedging("demo", "Demo", 1_000.0);
        broker.set_symbol_spec(
            "USDJPY",
            SymbolSpec {
                tick_size: 1e-3,
                tick_value: 0.01,
                contract_size: 100_000.0,
                swap: None,
            },
        );
        broker.set_costs(CostModel {
            spread_pips: 1.2,
            ..CostModel::default()
        });
        broker.on_tick("USDJPY", 148.000, 148.002);
        let ack = broker
            .place(
                "demo",
                &OrderIntent {
                    symbol: "USDJPY".into(),
                    side: Side::Buy,
                    kind: OrderType::Market,
                    lots: 0.1,
                    price: None,
                    stop: None,
                    take: None,
                },
                "j",
            )
            .unwrap();
        // Mid 148.001 + 0.6 pip, where a JPY pip is 0.01.
        assert!(
            (ack.filled_price.unwrap() - 148.007).abs() < 1e-9,
            "{:?}",
            ack.filled_price
        );
    }

    #[test]
    fn a_stop_inside_a_gap_fills_at_the_gap_price() {
        let mut broker = PaperBroker::hedging("demo", "Demo", 1_000.0);
        spec(&mut broker);
        broker.on_tick("EURUSD", 1.1000, 1.1000);
        let mut buy = market(Side::Buy, 1.0);
        buy.stop = Some(1.0990);
        broker.place("demo", &buy, "g").unwrap();
        // The market jumps the stop: the fill is the price it gapped to.
        broker.on_tick("EURUSD", 1.0980, 1.0980);
        let closed = broker
            .events()
            .into_iter()
            .find_map(|event| match event {
                BrokerEvent::Closed { price, .. } => Some(price),
                _ => None,
            })
            .expect("the stop fired");
        assert!((closed - 1.0980).abs() < 1e-9, "{closed}");
    }

    #[test]
    fn slippage_is_charged_only_in_the_adverse_direction() {
        let mut broker = PaperBroker::hedging("demo", "Demo", 1_000.0);
        spec(&mut broker);
        broker.set_costs(CostModel {
            slippage_pips: 0.3,
            ..CostModel::default()
        });
        broker.on_tick("EURUSD", 1.1000, 1.1001);
        let buy = broker.place("demo", &market(Side::Buy, 0.1), "b").unwrap();
        assert!((buy.filled_price.unwrap() - 1.10013).abs() < 1e-9);
        let sell = broker.place("demo", &market(Side::Sell, 0.1), "s").unwrap();
        assert!((sell.filled_price.unwrap() - 1.09997).abs() < 1e-9);
        // A limit fills at its price or better: slipping it would fill through
        // the limit the trader asked for.
        let limit = broker
            .place(
                "demo",
                &OrderIntent {
                    symbol: "EURUSD".into(),
                    side: Side::Buy,
                    kind: OrderType::Limit,
                    lots: 0.1,
                    price: Some(1.1002),
                    stop: None,
                    take: None,
                },
                "l",
            )
            .unwrap();
        // The ask, not the limit: a fill is at its price or better, and a
        // limit that would slip past itself is not a limit.
        assert_eq!(limit.filled_price, Some(1.1001));
    }

    #[test]
    fn a_stop_fills_on_the_tick_that_reaches_it_and_no_earlier() {
        let mut broker = PaperBroker::hedging("demo", "Demo", 1_000.0);
        spec(&mut broker);
        broker.on_tick("EURUSD", 1.1000, 1.1000);
        let mut buy = market(Side::Buy, 1.0);
        buy.stop = Some(1.0990);
        broker.place("demo", &buy, "t").unwrap();
        broker.set_time(2_000);
        broker.on_tick("EURUSD", 1.0995, 1.0995);
        assert!(!broker
            .events()
            .iter()
            .any(|event| matches!(event, BrokerEvent::Closed { .. })));
        broker.set_time(3_000);
        broker.on_tick("EURUSD", 1.0985, 1.0985);
        let exit = broker
            .deals("demo", 0)
            .into_iter()
            .find(|deal| deal.kind == FillKind::Exit)
            .expect("the exit deal");
        assert_eq!(
            exit.ts, 3_000,
            "a fill cannot predate the tick that caused it"
        );
    }

    #[test]
    fn commission_per_lot_is_charged_on_every_deal() {
        let mut broker = PaperBroker::hedging("demo", "Demo", 1_000.0);
        spec(&mut broker);
        broker.set_costs(CostModel {
            commission_per_lot: 7.0,
            ..CostModel::default()
        });
        broker.on_tick("EURUSD", 1.1000, 1.1000);
        let ack = broker.place("demo", &market(Side::Buy, 0.5), "c").unwrap();
        assert_eq!(ack.status, OrderStatus::Filled);
        let position = broker.positions("demo")[0].id.clone();
        broker
            .close(
                "demo",
                &PartClose {
                    position_id: position,
                    lots: 0.5,
                },
            )
            .unwrap();
        let commission: f64 = broker
            .deals("demo", 0)
            .iter()
            .map(|deal| deal.commission)
            .sum();
        assert!((commission - 7.0).abs() < 1e-9, "{commission}");
        let balance = broker.balance("demo").expect("balance").balance;
        assert!((balance - 993.0).abs() < 1e-9, "{balance}");
    }

    /// 70.20/70.23: a converter quote older than the limit makes a cross pair
    /// unpriced by name; a fresh tick restores the rate, and a closed market
    /// holds its last quote rather than counting as stale.
    #[test]
    fn a_stale_converter_leaves_a_cross_book_unpriced() {
        let mut broker = PaperBroker::hedging("demo", "Demo", 10_000.0);
        broker.set_market_hours(
            "GBPUSD",
            MarketHours {
                schedule: vec![(22 * 3_600, 5 * 86_400 + 22 * 3_600)],
                timezone: "UTC".to_owned(),
                holidays: Vec::new(),
            },
        );
        broker.set_symbol_spec(
            "EURGBP",
            SymbolSpec {
                tick_size: 1e-4,
                tick_value: 10.0,
                contract_size: 100_000.0,
                swap: None,
            },
        );
        broker.set_time(1_000);
        broker.on_tick("EURGBP", 0.86, 0.8602);
        broker.on_tick("GBPUSD", 1.25, 1.2502);
        buy(&mut broker, "EURGBP", 0.1, None, "cross");
        assert!((broker.conversion("EURGBP").expect("fresh") - 1.2501).abs() < 1e-9);

        broker.set_time(1_121);
        assert!(
            broker.conversion("EURGBP").is_err(),
            "a converter quote older than 120 s must be stale"
        );
        let balance = broker.balance("demo").expect("balance");
        assert_eq!(balance.unpriced, vec!["EURGBP".to_owned()]);
        let position = broker.positions("demo")[0].id.clone();
        let error = broker
            .close(
                "demo",
                &PartClose {
                    position_id: position,
                    lots: 0.1,
                },
            )
            .expect_err("a stale converter refuses the close");
        assert!(
            matches!(error, BrokerError::Rejected(ref reason) if reason.contains("GBPUSD")),
            "{error:?}"
        );

        // A fresh converter tick restores the rate.
        broker.on_tick("GBPUSD", 1.26, 1.2602);
        assert!((broker.conversion("EURGBP").expect("fresh") - 1.2601).abs() < 1e-9);

        // Saturday 2024-01-06 00:00 UTC with FX hours: the market is closed,
        // so a quote held over the limit is not stale.
        let saturday = 1_704_499_200;
        broker.set_time(saturday);
        broker.on_tick("GBPUSD", 1.27, 1.2702);
        broker.set_time(saturday + 3_600);
        assert!(
            (broker.conversion("EURGBP").expect("weekend") - 1.2701).abs() < 1e-9,
            "a weekend close is not stale"
        );
    }

    /// 70.23: freshness follows the converter's trading hours, not the UTC
    /// weekday. Sunday 22:30 UTC is open (a 150 s old quote is stale), Friday
    /// 22:30 UTC and Saturday 12:00 UTC are closed (the last quote is held),
    /// and a symbol without hours is always open (its Saturday quote is stale).
    #[test]
    fn converter_freshness_follows_the_symbol_trading_hours() {
        let fx = MarketHours {
            // Sunday 22:00 UTC to Friday 22:00 UTC.
            schedule: vec![(22 * 3_600, 5 * 86_400 + 22 * 3_600)],
            timezone: "UTC".to_owned(),
            holidays: Vec::new(),
        };
        let mut broker = PaperBroker::hedging("demo", "Demo", 10_000.0);
        broker.set_market_hours("GBPUSD", fx);

        // Sunday 2024-01-07 22:30 UTC: market open, so a 150 s old quote is stale.
        let sunday = 1_704_666_600;
        broker.set_time(sunday - 150);
        broker.on_tick("GBPUSD", 1.25, 1.2502);
        broker.set_time(sunday);
        assert!(
            broker.conversion("EURGBP").is_err(),
            "Sunday 22:30 is open and a 150 s old quote is stale"
        );

        // Friday 2024-01-05 22:30 UTC: market closed, so the closing quote is held.
        let friday = 1_704_493_800;
        broker.set_time(friday - 150);
        broker.on_tick("GBPUSD", 1.25, 1.2502);
        broker.set_time(friday);
        assert!(
            (broker
                .conversion("EURGBP")
                .expect("closed market keeps the quote")
                - 1.2501)
                .abs()
                < 1e-9,
            "Friday 22:30 is closed and the closing quote is not stale"
        );

        // Saturday 2024-01-06 12:00 UTC: closed, so the quote is held past the limit.
        let saturday = 1_704_542_400;
        broker.set_time(saturday - 150);
        broker.on_tick("GBPUSD", 1.25, 1.2502);
        broker.set_time(saturday);
        assert!(
            (broker
                .conversion("EURGBP")
                .expect("closed market keeps the quote")
                - 1.2501)
                .abs()
                < 1e-9,
            "Saturday 12:00 is closed and the quote is not stale"
        );

        // No trading hours means always open: Saturday 12:00 goes stale.
        let mut always_open = PaperBroker::hedging("demo", "Demo", 10_000.0);
        always_open.set_time(saturday - 150);
        always_open.on_tick("GBPUSD", 1.25, 1.2502);
        always_open.set_time(saturday);
        assert!(
            always_open.conversion("EURGBP").is_err(),
            "a symbol without hours is always open, so its Saturday quote is stale"
        );
    }

    /// 70.20: modify refuses a stop or take on the wrong side of the order's
    /// price, and a price or stop off the tick grid.
    #[test]
    fn modify_refuses_a_wrong_side_or_off_grid_stop_and_price() {
        let mut broker = PaperBroker::hedging("demo", "Demo", 10_000.0);
        broker.set_execution_spec(
            "EURUSD",
            ExecutionSpec {
                tick_size: 1e-4,
                tick_value: 10.0,
                contract_size: 100_000.0,
                lot_step: 0.01,
                min_lot: 0.01,
                max_lot: 10.0,
                min_stop: 0.0,
            },
        );
        broker.on_tick("EURUSD", 1.1, 1.1002);
        let ack = broker
            .place(
                "demo",
                &OrderIntent {
                    symbol: "EURUSD".into(),
                    side: Side::Buy,
                    kind: OrderType::Limit,
                    lots: 1.0,
                    price: Some(1.09),
                    stop: None,
                    take: None,
                },
                "limit",
            )
            .expect("working order");
        let rejected = |result: Result<(), BrokerError>, needle: &str| {
            let error = result.expect_err("refused");
            assert!(
                matches!(error, BrokerError::Rejected(ref reason) if reason.contains(needle)),
                "{error:?}"
            );
        };
        rejected(
            broker.modify(
                "demo",
                &ack.order_id,
                &OrderPatch {
                    stop: Some(1.10),
                    ..OrderPatch::default()
                },
            ),
            "stop",
        );
        rejected(
            broker.modify(
                "demo",
                &ack.order_id,
                &OrderPatch {
                    take: Some(1.08),
                    ..OrderPatch::default()
                },
            ),
            "take",
        );
        rejected(
            broker.modify(
                "demo",
                &ack.order_id,
                &OrderPatch {
                    price: Some(1.09005),
                    ..OrderPatch::default()
                },
            ),
            "tick",
        );
        rejected(
            broker.modify(
                "demo",
                &ack.order_id,
                &OrderPatch {
                    stop: Some(1.08005),
                    ..OrderPatch::default()
                },
            ),
            "tick",
        );
        broker
            .modify(
                "demo",
                &ack.order_id,
                &OrderPatch {
                    stop: Some(1.08),
                    ..OrderPatch::default()
                },
            )
            .expect("a stop on the right side and grid is accepted");

        // A position's stop is checked against its entry too.
        broker.on_tick("EURUSD", 1.1, 1.1002);
        buy(&mut broker, "EURUSD", 1.0, None, "market");
        let position = broker.positions("demo")[0].id.clone();
        rejected(
            broker.modify(
                "demo",
                &position,
                &OrderPatch {
                    stop: Some(1.11),
                    ..OrderPatch::default()
                },
            ),
            "stop",
        );
    }

    /// Reviewer finding on 70.20: moving an order's price must not strand its
    /// existing stop on the wrong side or inside the venue minimum distance.
    #[test]
    fn modify_refuses_a_price_move_that_strands_the_existing_stop() {
        let mut broker = PaperBroker::hedging("demo", "Demo", 10_000.0);
        let spec: ExecutionSpec = serde_json::from_value(serde_json::json!({
            "tickSize": 0.0001,
            "tickValue": 10.0,
            "contractSize": 100_000.0,
            "lotStep": 0.01,
            "minLot": 0.01,
            "maxLot": 10.0,
            "minStop": 0.005
        }))
        .expect("an execution spec with the venue minimum stop");
        broker.set_execution_spec("EURUSD", spec);
        broker.on_tick("EURUSD", 1.1, 1.1002);
        let ack = broker
            .place(
                "demo",
                &OrderIntent {
                    symbol: "EURUSD".into(),
                    side: Side::Buy,
                    kind: OrderType::Limit,
                    lots: 1.0,
                    price: Some(1.09),
                    stop: None,
                    take: None,
                },
                "limit",
            )
            .expect("working order");
        broker
            .modify(
                "demo",
                &ack.order_id,
                &OrderPatch {
                    stop: Some(1.08),
                    ..OrderPatch::default()
                },
            )
            .expect("a stop 100 pips below is accepted");
        let rejected = |result: Result<(), BrokerError>, needle: &str| {
            let error = result.expect_err("refused");
            assert!(
                matches!(error, BrokerError::Rejected(ref reason) if reason.contains(needle)),
                "{error:?}"
            );
        };
        // 1.082 leaves the stop only 20 pips away, inside the 50-pip minimum.
        rejected(
            broker.modify(
                "demo",
                &ack.order_id,
                &OrderPatch {
                    price: Some(1.082),
                    ..OrderPatch::default()
                },
            ),
            "minimum stop",
        );
        // 1.07 puts the existing stop above a buy order's price.
        rejected(
            broker.modify(
                "demo",
                &ack.order_id,
                &OrderPatch {
                    price: Some(1.07),
                    ..OrderPatch::default()
                },
            ),
            "stop",
        );
    }

    /// 70.20: a stop or take inside the venue's minimum stop distance from
    /// the order's price (or a position's entry) is refused by that rule.
    #[test]
    fn modify_refuses_a_stop_inside_the_venue_min_stop() {
        let mut broker = PaperBroker::hedging("demo", "Demo", 10_000.0);
        let spec: ExecutionSpec = serde_json::from_value(serde_json::json!({
            "tickSize": 0.0001,
            "tickValue": 10.0,
            "contractSize": 100_000.0,
            "lotStep": 0.01,
            "minLot": 0.01,
            "maxLot": 10.0,
            "minStop": 0.005
        }))
        .expect("an execution spec with the venue minimum stop");
        broker.set_execution_spec("EURUSD", spec);
        broker.on_tick("EURUSD", 1.1, 1.1002);
        let ack = broker
            .place(
                "demo",
                &OrderIntent {
                    symbol: "EURUSD".into(),
                    side: Side::Buy,
                    kind: OrderType::Limit,
                    lots: 1.0,
                    price: Some(1.09),
                    stop: None,
                    take: None,
                },
                "limit",
            )
            .expect("working order");
        // 1.0855 is 45 pips from 1.09, inside the 50-pip minimum.
        let error = broker
            .modify(
                "demo",
                &ack.order_id,
                &OrderPatch {
                    stop: Some(1.0855),
                    ..OrderPatch::default()
                },
            )
            .expect_err("inside the venue minimum stop");
        assert!(
            matches!(error, BrokerError::Rejected(ref reason) if reason.contains("minimum stop")),
            "{error:?}"
        );
        let error = broker
            .modify(
                "demo",
                &ack.order_id,
                &OrderPatch {
                    take: Some(1.0945),
                    ..OrderPatch::default()
                },
            )
            .expect_err("take inside the venue minimum stop");
        assert!(
            matches!(error, BrokerError::Rejected(ref reason) if reason.contains("minimum stop")),
            "{error:?}"
        );
        broker
            .modify(
                "demo",
                &ack.order_id,
                &OrderPatch {
                    stop: Some(1.085),
                    ..OrderPatch::default()
                },
            )
            .expect("a stop exactly at the minimum distance is accepted");
    }

    /// 70.23 review: a stale inverse-only converter and a newer inverse quote
    /// must still name the age and limit, not claim there is no quote.
    #[test]
    fn converter_refusal_reports_the_newest_quote_of_either_pair() {
        let mut broker = PaperBroker::hedging("demo", "Demo", 10_000.0);
        broker.set_currency("GBP");

        // Account GBP, EURUSD quotes USD: the converter is the inverse GBPUSD.
        broker.set_time(1_000);
        broker.on_tick("GBPUSD", 1.25, 1.2502);
        broker.set_time(1_200);
        let error = broker.conversion("EURUSD").expect_err("stale inverse");
        assert!(error.contains("GBPUSD"), "{error}");
        assert!(error.contains("200"), "{error}");
        assert!(error.contains("120"), "{error}");

        // Both spellings have stale quotes; the refusal reports the newer age.
        let mut both = PaperBroker::hedging("demo", "Demo", 10_000.0);
        both.set_currency("GBP");
        both.set_time(1_000);
        both.on_tick("USDGBP", 0.80, 0.8002);
        both.set_time(1_050);
        both.on_tick("GBPUSD", 1.25, 1.2502);
        both.set_time(1_400);
        let error = both.conversion("EURUSD").expect_err("stale both");
        assert!(error.contains("350"), "{error}");
        assert!(error.contains("GBPUSD"), "{error}");
        assert!(error.contains("120"), "{error}");

        // Two venue spellings of the same pair: the newest age wins, not
        // whichever key the map happens to visit first.
        let mut aliases = PaperBroker::hedging("demo", "Demo", 10_000.0);
        aliases.set_time(1_000);
        aliases.on_tick("GBPUSD", 1.25, 1.2502);
        aliases.set_time(1_050);
        aliases.on_tick("GBP_USD", 1.25, 1.2502);
        aliases.set_time(1_400);
        let error = aliases.conversion("EURGBP").expect_err("stale alias");
        assert!(error.contains("350"), "{error}");
        assert!(error.contains("120"), "{error}");
    }
}

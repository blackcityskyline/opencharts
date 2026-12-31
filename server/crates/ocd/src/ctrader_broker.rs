//! cTrader orders (docs/ROADMAP.md → 57.1): the `BrokerAdapter` of 36.1 on the
//! demo venue.
//!
//! The feed of 31.x only reads prices and never sends an execution message.
//! This is the half that trades. An order is a request whose answer is an
//! execution *event* (`2126`) or an order error (`2132`); the venue pushes
//! those instead of answering with a `_RES`, and it also pushes events nobody
//! asked for on the same account, so a frame is taken only when it names the id
//! just sent (`ctrader::Expect`). Each operation runs on its own connection,
//! which keeps the correlation to one request. The 36.1 trait is synchronous
//! while the venue is not: `open` is async and does the handshake once, to learn
//! the account, its balance and one reconcile snapshot for the reads, and every
//! write blocks on the app's runtime (`block_in_place`, so the routes can call
//! it from `spawn_blocking` and from a worker alike).
//!
//! Idempotency is the venue's own `clientOrderId`: the same key with the same
//! intent is sent once and a repeat answers from the table here; the same key
//! with a different order is `IdempotencyReuseMismatch`. The table lives in this
//! adapter, so it dies with it. A **live** account is refused outright — 57.7 is
//! what opens that door.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::{Arc, Mutex as StdMutex};

use oc_core::broker::{
    broker_key, Account, AccountingMode, Balance, BrokerAdapter, BrokerError, BrokerEvent,
    Capabilities, CloseReason, Delivery, Order, OrderIntent, OrderPatch, OrderStatus, OrderType,
    PartClose, PlaceAck, Position, RateLimits, Side, UnknownResolution, OPEN_WITHOUT_PROTECTION,
};
use serde_json::{json, Value};
use sqlx::SqlitePool;

use crate::ctrader::{self, payload, Credentials, Error, Expect, SaveTokens, Session, SymbolInfo};
use crate::net::Route;

/// The proto's own enum values, by name. Never derived from a neighbour; the
/// numbers are from `openapi-proto-model`.
pub mod proto {
    /// `ProtoOAExecutionType`.
    pub const ACCEPTED: i64 = crate::ctrader::EXECUTION_ACCEPTED;
    pub const FILLED: i64 = 3;
    pub const REPLACED: i64 = 4;
    pub const CANCELLED: i64 = 5;
    pub const EXPIRED: i64 = 6;
    pub const REJECTED: i64 = 7;
    pub const CANCEL_REJECTED: i64 = 8;
    pub const PARTIAL_FILL: i64 = 11;

    /// `ProtoOAOrderStatus`.
    pub const STATUS_ACCEPTED: i64 = 1;
    pub const STATUS_FILLED: i64 = 2;
    pub const STATUS_REJECTED: i64 = 3;
    pub const STATUS_EXPIRED: i64 = 4;
    pub const STATUS_CANCELLED: i64 = 5;

    /// `ProtoOAOrderType`.
    pub const MARKET: i64 = 1;
    pub const LIMIT: i64 = 2;
    pub const STOP: i64 = 3;

    /// `ProtoOATradeSide`.
    pub const BUY: i64 = 1;
    pub const SELL: i64 = 2;

    /// `ProtoOAAccountType.NETTED`; `HEDGED` is the proto's default (0).
    pub const NETTED: i64 = 1;

    /// `ProtoOADealStatus`.
    pub const DEAL_FILLED: i64 = 2;
    pub const DEAL_PARTIALLY_FILLED: i64 = 3;
    pub const DEAL_REJECTED: i64 = 4;
    pub const DEAL_INTERNALLY_REJECTED: i64 = 5;
    pub const DEAL_ERROR: i64 = 6;
    pub const DEAL_MISSED: i64 = 7;
}

/// One row of `2125`: what the venue said it held at the handshake.
#[derive(Clone, Default)]
pub struct Snapshot {
    pub positions: Vec<Position>,
    pub orders: Vec<Order>,
    /// The positions' own `usedMargin`, summed in the deposit currency.
    pub margin_used: f64,
}

/// What one idempotency key produced, and for which order.
#[derive(Clone)]
struct Seen {
    ack: PlaceAck,
    intent: OrderIntent,
}

/// Where unresolved order keys are persisted (72.2): the stored account UUID
/// and the server's writer pool. The venue's own account id is not unique
/// across accounts in a different environment, so the store keys by UUID.
#[derive(Clone)]
pub struct UnknownStore {
    pub(crate) pool: SqlitePool,
    pub(crate) account_id: String,
}

impl UnknownStore {
    pub fn new(pool: SqlitePool, account_id: impl Into<String>) -> Self {
        Self {
            pool,
            account_id: account_id.into(),
        }
    }
}

/// The order connection of one `ctrader` account.
pub struct CtraderBroker {
    url: String,
    /// Shared with the refresh callback path: a handshake can rotate the pair
    /// while the adapter stays alive, and the next write must use the new one.
    credentials: Arc<StdMutex<Credentials>>,
    /// Called with a refreshed token pair; `None` when the caller keeps no
    /// store, and then a refresh is only for this process.
    save: Option<SaveTokens>,
    route: Route,
    /// The runtime the writes block on: the venue is async, the trait is not.
    handle: tokio::runtime::Handle,
    account: Account,
    accounts: Vec<Account>,
    /// `EURUSD` → the venue's row, for the volume's cents and the id.
    symbols: HashMap<String, SymbolInfo>,
    snapshot: Snapshot,
    balance: Option<Balance>,
    /// Events the venue reported since the last `events()`.
    events: Vec<BrokerEvent>,
    /// Idempotency key → the ack it produced.
    seen: HashMap<String, Seen>,
    /// A key whose write went out and whose answer never came: the order may be
    /// live, so a retry is refused until the trader looks at the account. The
    /// creation time is the start of the deal history search.
    unknown: HashMap<String, (OrderIntent, i64)>,
    /// Operation keys (modify/cancel/close id) whose answer was lost.
    unknown_ops: HashSet<String>,
    /// Durable home for `unknown` and `seen` (72.2); `None` in unit tests that
    /// only exercise one process lifetime.
    unknown_store: Option<UnknownStore>,
    /// A live account is read-only until 57.7.
    live: bool,
}

impl CtraderBroker {
    /// The handshake the trait's reads need: the account row, its mode, its
    /// balance, every account the token sees, and one reconcile.
    ///
    /// `save` is the account store's token saver: the venue kills the old pair
    /// the moment it refreshes, and this adapter shares the credential with the
    /// feed, so a refresh that is not written back stops the feed.
    pub async fn open(
        url: &str,
        credentials: &Credentials,
        prefix: &str,
        route: &Route,
        save: Option<SaveTokens>,
        unknown_store: Option<UnknownStore>,
    ) -> Result<Self, BrokerError> {
        let handle = tokio::runtime::Handle::try_current().map_err(|_| {
            BrokerError::Rejected("the ctrader order adapter needs a runtime".to_owned())
        })?;
        let mut session = ctrader::authorize(url, credentials, save.clone(), route)
            .await
            .map_err(open_error)?;
        session.load_symbols().await.map_err(open_error)?;
        let trader = trader_of(&mut session).await.ok_or_else(|| {
            BrokerError::Auth("the venue did not answer 2121 for this account".to_owned())
        })?;
        let currency = currency_of(&mut session, &trader).await.ok_or_else(|| {
            BrokerError::Auth("the venue did not name the deposit currency".to_owned())
        })?;
        // `accountType` defaults to HEDGED in the proto, so only NETTED changes
        // the answer: a netting account has one position per symbol.
        let mode = match trader.get("accountType").and_then(Value::as_i64) {
            Some(proto::NETTED) => AccountingMode::Netting,
            _ => AccountingMode::Hedging,
        };
        let body = reconcile(&mut session)
            .await
            .map_err(BrokerError::Rejected)?;
        let mut snapshot = snapshot_of(&body, &session.names, prefix);
        let balance = balance_of(&trader, snapshot.margin_used);
        let mut seen: HashMap<String, Seen> = HashMap::new();
        let mut unknown: HashMap<String, (OrderIntent, i64)> = HashMap::new();
        if let Some(store) = &unknown_store {
            // 72.2: restore unresolved writes before the adapter serves reads.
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
                        unknown.insert(key.clone(), (intent.clone(), created_at));
                        if !snapshot.orders.iter().any(|row| {
                            row.idempotency_key == key && row.status == OrderStatus::Unknown
                        }) {
                            snapshot.orders.push(Order {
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
                                idempotency_key: key,
                            });
                        }
                    }
                    "seen" => {
                        if let Some(ack) = ack_json
                            .as_deref()
                            .and_then(|json| serde_json::from_str::<PlaceAck>(json).ok())
                        {
                            seen.insert(key, Seen { ack, intent });
                        }
                    }
                    _ => {}
                }
            }
        }
        let account = Account {
            id: session.account.ctid_trader_account_id.to_string(),
            label: session.account.broker_title_short.clone(),
            currency,
            mode,
        };
        let accounts = session
            .accounts
            .iter()
            .map(|row| Account {
                id: row.ctid_trader_account_id.to_string(),
                label: row.broker_title_short.clone(),
                currency: account.currency.clone(),
                mode,
            })
            .collect();
        let live = session.account.is_live;
        Ok(Self {
            url: url.to_owned(),
            credentials: Arc::new(StdMutex::new(Credentials {
                tokens: session.tokens.clone(),
                expires_at: session.expires_at,
                ..credentials.clone()
            })),
            save,
            route: route.clone(),
            handle,
            account,
            accounts,
            symbols: session.names,
            snapshot,
            balance,
            events: Vec::new(),
            seen,
            unknown,
            unknown_ops: HashSet::new(),
            unknown_store,
            live,
        })
    }

    /// `ctrader:EURUSD` / `ctrader.darwinex:XAUUSD` / `EUR/USD` → `EURUSD`.
    pub fn venue_symbol(symbol: &str) -> String {
        symbol
            .rsplit_once(':')
            .map(|(_, name)| name)
            .unwrap_or(symbol)
            .replace(['/', ' ', '_', '-'], "")
            .to_ascii_uppercase()
    }

    /// A live account never reaches the wire until 57.7.
    fn writable(&self) -> Result<(), BrokerError> {
        if self.live {
            return Err(BrokerError::Rejected(
                "a live cTrader account stays read-only until 57.7".to_owned(),
            ));
        }
        Ok(())
    }

    fn own(&self, account: &str) -> Result<(), BrokerError> {
        if account == self.account.id {
            Ok(())
        } else {
            Err(BrokerError::UnknownAccount)
        }
    }

    fn ctid(&self) -> i64 {
        self.account.id.parse::<i64>().unwrap_or_default()
    }

    /// A fresh connection, authorised the way the feed does it. One operation
    /// per connection: see the module comment. The symbol universe is not
    /// reloaded — `place` reads the handshake's copy.
    async fn connect(&self) -> Result<Session, BrokerError> {
        let credentials = self.credentials.lock().expect("credential lock").clone();
        let session = ctrader::authorize(&self.url, &credentials, self.save.clone(), &self.route)
            .await
            .map_err(refusal)?;
        {
            let mut stored = self.credentials.lock().expect("credential lock");
            stored.tokens = session.tokens.clone();
            stored.expires_at = session.expires_at;
        }
        Ok(session)
    }

    /// Run the venue's I/O on the app's runtime. The trait is synchronous, so a
    /// caller on a runtime worker hands it back first; `spawn_blocking` (the
    /// routes' path) is already outside the reactor and needs nothing.
    fn run<T>(
        &self,
        future: impl Future<Output = Result<T, BrokerError>>,
    ) -> Result<T, BrokerError> {
        if tokio::runtime::Handle::try_current().is_ok() {
            tokio::task::block_in_place(|| self.handle.block_on(future))
        } else {
            self.handle.block_on(future)
        }
    }

    fn persist_unknown(
        &self,
        key: &str,
        intent: &OrderIntent,
        created_at: i64,
    ) -> Result<(), BrokerError> {
        let Some(store) = self.unknown_store.clone() else {
            return Ok(());
        };
        let intent_json = serde_json::to_string(intent)
            .map_err(|error| BrokerError::Rejected(format!("could not encode order: {error}")))?;
        let key = key.to_owned();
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
            .bind(crate::now_seconds())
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

    /// Send one execution message and wait for the frame that answers it.
    fn write_request(
        &self,
        kind: u16,
        body: Value,
        expect: Expect<'_>,
    ) -> Result<Value, BrokerError> {
        self.run(async {
            let mut session = self.connect().await?;
            session
                .connection
                .send_execution(kind, body)
                .await
                .map_err(write_error)?;
            session
                .connection
                .next_execution(expect)
                .await
                .map_err(lost)
        })
    }

    /// Remember an operation whose answer was lost; a retry of the same
    /// operation is refused until reconciliation.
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

    /// Record a refusal as the broker event the routes and the journal
    /// understand, then hand the error back unchanged.
    fn noted(&mut self, key: &str, error: BrokerError) -> BrokerError {
        if let BrokerError::Rejected(reason) = &error {
            self.events.push(BrokerEvent::Rejected {
                idempotency_key: key.to_owned(),
                reason: reason.clone(),
                ts: crate::now_seconds(),
            });
        }
        error
    }

    /// The venue's answer as the ack, pushing the fill's event and returning the
    /// position the fill opened, when it opened one.
    fn ack_of(
        &mut self,
        key: &str,
        body: &Value,
        intent: &OrderIntent,
        info: &SymbolInfo,
    ) -> Result<(PlaceAck, Option<Position>), BrokerError> {
        if let Some(code) = body.get("errorCode").and_then(Value::as_str) {
            let description = body
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let reason = format!("{code}: {description}");
            self.events.push(BrokerEvent::Rejected {
                idempotency_key: key.to_owned(),
                reason: reason.clone(),
                ts: crate::now_seconds(),
            });
            return Err(BrokerError::Rejected(reason));
        }
        let execution = body
            .get("executionType")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        if matches!(execution, proto::REJECTED | proto::CANCEL_REJECTED) {
            let reason = format!("the venue rejected the order (execution {execution})");
            self.events.push(BrokerEvent::Rejected {
                idempotency_key: key.to_owned(),
                reason: reason.clone(),
                ts: crate::now_seconds(),
            });
            return Err(BrokerError::Rejected(reason));
        }
        let order = body.get("order").unwrap_or(&Value::Null);
        let position = body.get("position").unwrap_or(&Value::Null);
        let deal = body.get("deal").unwrap_or(&Value::Null);
        let position_id = position
            .get("positionId")
            .and_then(Value::as_i64)
            .or_else(|| deal.get("positionId").and_then(Value::as_i64));
        let order_id = order
            .get("orderId")
            .and_then(Value::as_i64)
            .or(position_id)
            .ok_or_else(|| {
                BrokerError::Rejected("the venue answered without an order id".to_owned())
            })?;
        let filled = matches!(execution, proto::FILLED | proto::PARTIAL_FILL);
        // A deal is the fill's own price; the order carries it when the venue
        // folded the deal into the order.
        let price = deal
            .get("executionPrice")
            .and_then(Value::as_f64)
            .or_else(|| order.get("executionPrice").and_then(Value::as_f64))
            .or_else(|| position.get("price").and_then(Value::as_f64));
        let ts = {
            let deal_ts = seconds(deal.get("executionTimestamp"));
            if deal_ts > 0 {
                deal_ts
            } else {
                seconds(order.get("utcLastUpdateTimestamp"))
            }
        };
        let lots = match deal.get("filledVolume").and_then(Value::as_i64) {
            Some(volume) => lots_of(volume, info.lot_size)?,
            None => intent.lots,
        };
        // The fill's lots are the deal's volume; the position's own volume is
        // the whole netted position after a netting merge.
        let position_lots = position
            .get("tradeData")
            .and_then(|trade| trade.get("volume"))
            .and_then(Value::as_i64)
            .map(|volume| lots_of(volume, info.lot_size))
            .transpose()?
            .unwrap_or(lots);
        let (commission, costs_unknown) = fill_commission(deal);
        let opened = if filled {
            self.events.push(BrokerEvent::Filled {
                order_id: order_id.to_string(),
                position_id: position_id.map(|id| id.to_string()),
                symbol: intent.symbol.clone(),
                side: intent.side,
                price: priced(price, "a fill"),
                lots,
                commission,
                // An entry pays no financing; a close carries it (70.17).
                swap: 0.0,
                costs_unknown,
                entry_time_unknown: false,
                ts,
            });
            position_id.map(|id| Position {
                id: id.to_string(),
                symbol: intent.symbol.clone(),
                side: intent.side,
                lots: position_lots,
                entry: priced(price, "a fill"),
                stop: intent.stop,
                take: intent.take,
                opened_at: ts.max(1),
            })
        } else {
            None
        };
        let status = match execution {
            proto::FILLED => OrderStatus::Filled,
            proto::CANCELLED | proto::EXPIRED => OrderStatus::Cancelled,
            // A partial fill leaves the rest of the order working.
            _ => OrderStatus::Working,
        };
        Ok((
            PlaceAck {
                order_id: order_id.to_string(),
                status,
                // Only a full fill has a price the whole order traded at.
                filled_price: (execution == proto::FILLED).then(|| priced(price, "a fill")),
                filled_lots: filled.then_some(lots),
                position_id: None,
                warning: None,
                warning_reason: None,
            },
            opened,
        ))
    }

    /// Remember an ack and put its row in the reads, so an id the adapter just
    /// returned can be amended, cancelled or closed.
    fn absorb(
        &mut self,
        key: &str,
        ack: Option<PlaceAck>,
        opened: Option<Position>,
        protected: bool,
    ) {
        let Some(ack) = ack else { return };
        let seen = self.seen.get(key).cloned();
        let Some(Seen { intent, .. }) = seen else {
            return;
        };
        match opened {
            Some(mut position) => {
                // A refused protection amend leaves the position naked; the
                // book must not claim a stop it does not have.
                if !protected {
                    position.stop = None;
                    position.take = None;
                }
                // A netting account reports the merged position under its
                // existing id, so replace that row with the venue's numbers
                // instead of keeping the stale snapshot. A reply naming a new
                // id is a separate position (the fixed legacy fixture reports
                // one even when its account says netted).
                if self.account.mode == AccountingMode::Netting {
                    if let Some(index) = self
                        .snapshot
                        .positions
                        .iter()
                        .position(|row| row.id == position.id)
                    {
                        self.snapshot.positions[index] = position;
                    } else {
                        self.snapshot.positions.push(position);
                    }
                } else {
                    self.snapshot.positions.push(position);
                }
            }
            // A filled or refused order rests nowhere.
            None if ack.status != OrderStatus::Working => {}
            None => self.snapshot.orders.push(Order {
                id: ack.order_id.clone(),
                symbol: intent.symbol.clone(),
                side: intent.side,
                kind: intent.kind,
                lots: intent.lots,
                price: intent.price,
                stop: intent.stop,
                take: intent.take,
                status: ack.status,
                created_at: crate::now_seconds(),
                filled_at: None,
                idempotency_key: key.to_owned(),
            }),
        }
    }
}

impl CtraderBroker {
    /// 72.2 test seam: report a dropped stream without changing the book.
    pub fn simulate_disconnect(&mut self, reason: &str) {
        self.events.push(BrokerEvent::Disconnected {
            reason: reason.to_owned(),
            ts: crate::now_seconds(),
        });
    }

    /// The venue's own account id, the argument the trait methods take.
    pub(crate) fn venue_account_id(&self) -> String {
        self.account.id.clone()
    }

    /// The contract specs of every symbol the handshake loaded, keyed by the
    /// terminal id. 72.1: journal valuation and reconciliation use the venue's
    /// own digits and lot size rather than a guess from the ticker.
    pub(crate) fn symbol_specs(&self) -> HashMap<String, oc_core::journal::SymbolSpec> {
        self.symbols
            .values()
            .map(|info| {
                let symbol = ctrader::symbol_of(info);
                let swap = oc_core::journal::SwapProfile::for_symbol(
                    &symbol.category,
                    Some(&symbol.source),
                    Some(oc_core::costs::class_of(&symbol.name)),
                );
                (
                    symbol.id,
                    oc_core::journal::SymbolSpec {
                        tick_size: symbol.tick_size,
                        tick_value: symbol.tick_value,
                        contract_size: symbol.contract_size,
                        swap: Some(swap),
                    },
                )
            })
            .collect()
    }
}

impl CtraderBroker {
    /// 70.24 (5): turn matched opening and closing deals into journal events.
    /// The opening deal carries the entry commission, the closing deal's
    /// `closePositionDetail` the exit gross, commission and swap.
    fn deal_events(
        &self,
        opening: &[&Value],
        closing: &[&Value],
    ) -> Result<Vec<BrokerEvent>, BrokerError> {
        let mut opening_sorted = opening.to_vec();
        opening_sorted.sort_by_key(|deal| {
            deal.get("executionTimestamp")
                .and_then(Value::as_i64)
                .unwrap_or(0)
        });
        let mut closing_sorted = closing.to_vec();
        closing_sorted.sort_by_key(|deal| {
            deal.get("executionTimestamp")
                .and_then(Value::as_i64)
                .unwrap_or(0)
        });
        let mut events: Vec<BrokerEvent> = Vec::new();
        let mut opened_lots = 0.0;
        for deal in &opening_sorted {
            let (symbol, info) = self.symbol_for_deal(deal)?;
            let side = side_of(deal_i64(deal, "tradeSide")?).ok_or_else(|| {
                BrokerError::Rejected("a deal in history has an unknown trade side".to_owned())
            })?;
            let lots = opening_lots(deal, info)?;
            let price = deal
                .get("executionPrice")
                .and_then(Value::as_f64)
                .ok_or_else(|| {
                    BrokerError::Rejected("an opening deal in history has no price".to_owned())
                })?;
            let (commission, costs_unknown) = fill_commission(deal);
            let ts = deal_seconds(deal);
            events.push(BrokerEvent::Filled {
                order_id: deal_i64(deal, "orderId")?.to_string(),
                position_id: Some(deal_i64(deal, "positionId")?.to_string()),
                symbol,
                side,
                price,
                lots,
                commission,
                swap: 0.0,
                costs_unknown,
                entry_time_unknown: false,
                ts,
            });
            opened_lots += lots;
        }
        if opening_sorted.is_empty() && !closing_sorted.is_empty() {
            let first = closing_sorted[0];
            let (symbol, _) = self.symbol_for_deal(first)?;
            let detail = first
                .get("closePositionDetail")
                .and_then(Value::as_object)
                .ok_or_else(|| {
                    BrokerError::Rejected("a closing deal has no close detail".to_owned())
                })?;
            let entry_price = detail
                .get("entryPrice")
                .and_then(Value::as_f64)
                .ok_or_else(|| {
                    BrokerError::Rejected("a closing deal has no entry price".to_owned())
                })?;
            let closing_side = side_of(deal_i64(first, "tradeSide")?).ok_or_else(|| {
                BrokerError::Rejected("a closing deal has an unknown trade side".to_owned())
            })?;
            let side = match closing_side {
                Side::Buy => Side::Sell,
                Side::Sell => Side::Buy,
            };
            let mut total = 0.0;
            for deal in &closing_sorted {
                let (_, info) = self.symbol_for_deal(deal)?;
                total += closing_lots(deal, info)?;
            }
            // 70.26 (5): there is no opening deal, so the closing deal's
            // createTimestamp is not an entry time. Keep it only as a storage
            // anchor and mark the entry time unknown.
            let ts = first
                .get("createTimestamp")
                .and_then(Value::as_i64)
                .map(|ms| ms / 1000)
                .filter(|seconds| *seconds > 0)
                .unwrap_or_else(|| deal_seconds(first));
            events.push(BrokerEvent::Filled {
                order_id: deal_i64(first, "orderId")?.to_string(),
                position_id: Some(deal_i64(first, "positionId")?.to_string()),
                symbol,
                side,
                price: entry_price,
                lots: total,
                commission: 0.0,
                swap: 0.0,
                costs_unknown: true,
                entry_time_unknown: true,
                ts,
            });
            opened_lots = total;
        }
        let mut closed_lots = 0.0;
        for deal in &closing_sorted {
            let (_, info) = self.symbol_for_deal(deal)?;
            let detail = deal
                .get("closePositionDetail")
                .and_then(Value::as_object)
                .ok_or_else(|| {
                    BrokerError::Rejected("a closing deal has no close detail".to_owned())
                })?;
            let lots = closing_lots(deal, info)?;
            let price = deal
                .get("executionPrice")
                .and_then(Value::as_f64)
                .ok_or_else(|| {
                    BrokerError::Rejected("a closing deal in history has no price".to_owned())
                })?;
            let gross = detail
                .get("grossProfit")
                .and_then(Value::as_i64)
                .map(|raw| {
                    let scale = detail
                        .get("moneyDigits")
                        .and_then(Value::as_u64)
                        .unwrap_or_else(|| digits(deal));
                    raw as f64 / 10_f64.powi(scale as i32)
                });
            let (commission, swap, costs_unknown) = close_costs(deal);
            closed_lots += lots;
            events.push(BrokerEvent::Closed {
                position_id: deal_i64(deal, "positionId")?.to_string(),
                price,
                lots,
                reason: if closed_lots + 1e-9 >= opened_lots {
                    CloseReason::Full
                } else {
                    CloseReason::Partial
                },
                gross,
                commission,
                swap,
                costs_unknown,
                ts: deal_seconds(deal),
            });
        }
        Ok(events)
    }

    fn symbol_for_deal<'a>(
        &'a self,
        deal: &Value,
    ) -> Result<(String, &'a SymbolInfo), BrokerError> {
        let id = deal_i64(deal, "symbolId")?;
        let info = self
            .symbols
            .values()
            .find(|info| info.symbol_id == id)
            .ok_or_else(|| {
                BrokerError::Rejected(format!("deal history names an unknown symbol id {id}"))
            })?;
        Ok((format!("ctrader:{}", info.native()), info))
    }
}

impl BrokerAdapter for CtraderBroker {
    fn test_connection(&mut self) -> Result<(), String> {
        // `open` made the handshake: an adapter that exists has a live session.
        Ok(())
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            mode: self.account.mode,
            partial_close: true,
            modify_sl_tp: true,
            delivery: Delivery::Stream,
            // The venue serves years of bars; the feed pages them.
            history_depth_days: 3650,
            rate_limits: RateLimits {
                per_second: 50,
                per_minute: 0,
            },
            // Margin comes from the positions the venue reported; equity is the
            // balance, which is the deposit currency's own number.
            account_metrics: true,
            read_only: self.live,
        }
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
            self.snapshot.positions.clone()
        } else {
            Vec::new()
        }
    }

    fn orders(&self, account: &str) -> Vec<Order> {
        if account == self.account.id {
            self.snapshot.orders.clone()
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
        // `clientOrderId` MaxLength is 50; the venue receives a stable short key
        // while the full key stays in `seen`, `unknown`, events and the ledger.
        let venue_key = broker_key(key);
        if let Some(seen) = self.seen.get(key) {
            if seen.intent != *intent {
                return Err(BrokerError::IdempotencyReuseMismatch);
            }
            return Ok(seen.ack.clone());
        }
        if let Some((pending, _)) = self.unknown.get(key) {
            if *pending != *intent {
                return Err(BrokerError::IdempotencyReuseMismatch);
            }
            return Err(BrokerError::UnknownOutcome(
                "an earlier attempt with this key was not answered".to_owned(),
            ));
        }
        let name = Self::venue_symbol(&intent.symbol);
        let Some(info) = self.symbols.get(&name).cloned() else {
            return Err(self.noted(
                key,
                BrokerError::Rejected(format!("the venue does not list {name}")),
            ));
        };
        let body = match order_payload(self.ctid(), &info, intent, &venue_key) {
            Ok(body) => body,
            Err(error) => return Err(self.noted(key, error)),
        };
        // A market order cannot carry its protection (the proto refuses SL/TP on
        // one); it is set on the position the fill creates, in the same
        // connection.
        let protect =
            intent.kind == OrderType::Market && (intent.stop.is_some() || intent.take.is_some());
        // A pending order rests at the venue: its answer is the acceptance, not
        // a fill that may be hours away.
        let expect = match intent.kind {
            OrderType::Market => Expect::client(&venue_key),
            _ => Expect::resting(&venue_key),
        };
        // From here on the order may be on the venue: a lost answer keeps the
        // key, so a retry cannot send a second one. Persist it before the wire
        // so a restart cannot forget the key.
        let created_at = crate::now_seconds();
        self.unknown
            .insert(key.to_owned(), (intent.clone(), created_at));
        if let Err(error) = self.persist_unknown(key, intent, created_at) {
            self.unknown.remove(key);
            return Err(self.noted(key, error));
        }
        let outcome = self.run(async {
            let mut session = self.connect().await?;
            session
                .connection
                .send_execution(payload::NEW_ORDER, body.clone())
                .await
                .map_err(write_error)?;
            let answer = session
                .connection
                .next_execution(expect)
                .await
                .map_err(lost)?;
            if !protect {
                return Ok((answer, None));
            }
            let Some(position) = position_id_of(&answer) else {
                // A rejected order is `ack_of`'s to report; anything else left
                // the position unprotected.
                let rejected = matches!(
                    execution_of(&answer),
                    proto::REJECTED | proto::CANCEL_REJECTED
                );
                return Ok((
                    answer,
                    (!rejected).then(|| {
                        BrokerError::Rejected(
                            "the venue took the order without naming a position, so its stop \
                             and take were not set"
                                .to_owned(),
                        )
                    }),
                ));
            };
            let body = protection_payload(self.ctid(), position, intent);
            let unprotected = match session
                .connection
                .send_execution(payload::AMEND_POSITION_SLTP, body)
                .await
            {
                Ok(()) => match session
                    .connection
                    .next_execution(Expect::position(position))
                    .await
                {
                    Ok(answer) => ensure_ok(&answer).err(),
                    Err(error) => Some(BrokerError::Rejected(format!(
                        "the order filled but its protection was not confirmed: {}",
                        message(&error)
                    ))),
                },
                Err(error) => Some(BrokerError::Rejected(format!(
                    "the order filled but its protection could not be sent: {}",
                    message(&error)
                ))),
            };
            Ok((answer, unprotected))
        });
        let (answer, unprotected) =
            match outcome {
                Ok(value) => value,
                Err(error) => {
                    // A refusal is the venue's answer; a lost one is not, and its
                    // key stays in flight. The unknown order is listed by name so
                    // the owner and reconciliation can see it.
                    if matches!(error, BrokerError::UnknownOutcome(_)) {
                        if !self.snapshot.orders.iter().any(|row| {
                            row.idempotency_key == key && row.status == OrderStatus::Unknown
                        }) {
                            self.snapshot.orders.push(Order {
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
                            });
                        }
                    } else {
                        self.unknown.remove(key);
                        if let Err(error) = self.delete_stored(key) {
                            tracing::warn!(?error, key, "could not clear refused order");
                        }
                    }
                    return Err(self.noted(key, error));
                }
            };
        self.unknown.remove(key);
        let (mut ack, opened) = match self.ack_of(key, &answer, intent, &info) {
            Ok(value) => value,
            Err(error) => {
                if let Err(error) = self.delete_stored(key) {
                    tracing::warn!(?error, key, "could not clear rejected order");
                }
                return Err(error);
            }
        };
        // 70.24 (6): a fill whose protection could not be set is not an order
        // failure. Name it with the position id, persist it in `seen`, and
        // return it as a success so the route and UI offer set-protection and
        // close instead of reporting the order refused.
        let unprotected_position = unprotected.is_some() && opened.is_some();
        if let Some(error) = unprotected.as_ref() {
            if let Some(position) = opened.as_ref() {
                ack.position_id = Some(position.id.clone());
                ack.warning = Some(OPEN_WITHOUT_PROTECTION.to_owned());
                ack.warning_reason = Some(broker_reason(error));
            }
        }
        // Remember before the outcome is returned: a retry of the same key
        // must answer this order, not place a second one.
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
        self.absorb(key, Some(ack.clone()), opened, unprotected.is_none());
        if let Some(error) = unprotected {
            if unprotected_position {
                return Ok(ack);
            }
            return Err(self.noted(key, error));
        }
        Ok(ack)
    }

    fn modify(&mut self, account: &str, id: &str, patch: &OrderPatch) -> Result<(), BrokerError> {
        self.writable()?;
        self.own(account)?;
        let numeric = id.parse::<i64>().map_err(|_| BrokerError::UnknownOrder)?;
        let ctid = self.ctid();
        if let Some(current) = self
            .snapshot
            .positions
            .iter()
            .find(|row| row.id == id)
            .cloned()
        {
            if patch.price.is_some() || patch.lots.is_some() {
                return Err(BrokerError::Rejected(
                    "a position is amended at its stop and take only".to_owned(),
                ));
            }
            if patch.stop.is_none()
                && patch.take.is_none()
                && !patch.clear_stop
                && !patch.clear_take
            {
                return Err(BrokerError::Rejected(
                    "the amend names no stop and no take".to_owned(),
                ));
            }
            let effective_stop = if patch.clear_stop {
                None
            } else {
                patch.stop.or(current.stop)
            };
            let effective_take = if patch.clear_take {
                None
            } else {
                patch.take.or(current.take)
            };
            let op = format!("modify:{id}");
            self.begin_op(&op)?;
            let mut body = json!({ "ctidTraderAccountId": ctid, "positionId": numeric });
            let object = body.as_object_mut().expect("object");
            // 70.26 (1): the venue removes a level the amend leaves out, so
            // always send both, the patch laid over the adapter's values.
            if let Some(stop) = effective_stop {
                object.insert("stopLoss".to_owned(), json!(stop));
            }
            if let Some(take) = effective_take {
                object.insert("takeProfit".to_owned(), json!(take));
            }
            let answer = match self.write_request(
                payload::AMEND_POSITION_SLTP,
                body,
                Expect::position(numeric),
            ) {
                Ok(answer) => answer,
                Err(error) => {
                    self.finish_op(&op, Some(&error));
                    return Err(self.noted(&op, error));
                }
            };
            if let Err(error) = ensure_ok(&answer) {
                self.finish_op(&op, Some(&error));
                return Err(self.noted(&op, error));
            }
            self.finish_op(&op, None);
            if let Some(row) = self.snapshot.positions.iter_mut().find(|row| row.id == id) {
                row.stop = effective_stop;
                row.take = effective_take;
            }
            return Ok(());
        }
        let order = self
            .snapshot
            .orders
            .iter()
            .find(|row| row.id == id)
            .cloned()
            .ok_or(BrokerError::UnknownOrder)?;
        if patch.price.is_none()
            && patch.stop.is_none()
            && patch.take.is_none()
            && patch.lots.is_none()
            && !patch.clear_stop
            && !patch.clear_take
        {
            return Err(BrokerError::Rejected(
                "the amend changes nothing".to_owned(),
            ));
        }
        let info = self
            .symbols
            .get(&Self::venue_symbol(&order.symbol))
            .cloned()
            .ok_or_else(|| {
                BrokerError::Rejected(format!(
                    "the venue does not list {}",
                    Self::venue_symbol(&order.symbol)
                ))
            })?;
        let mut body = json!({ "ctidTraderAccountId": ctid, "orderId": numeric });
        let object = body.as_object_mut().expect("object");
        // 70.26 (1): an order amend replaces the whole set; send price, stop,
        // take and volume together, the patch over the adapter's values.
        let lots = patch.lots.unwrap_or(order.lots);
        object.insert("volume".to_owned(), json!(volume_of(lots, info.lot_size)?));
        if let Some(price) = patch.price.or(order.price) {
            // A stop order moves on `stopPrice`, a limit on `limitPrice`.
            let field = match order.kind {
                OrderType::Stop => "stopPrice",
                _ => "limitPrice",
            };
            object.insert(field.to_owned(), json!(price));
        }
        let effective_stop = if patch.clear_stop {
            None
        } else {
            patch.stop.or(order.stop)
        };
        let effective_take = if patch.clear_take {
            None
        } else {
            patch.take.or(order.take)
        };
        if let Some(stop) = effective_stop {
            object.insert("stopLoss".to_owned(), json!(stop));
        }
        if let Some(take) = effective_take {
            object.insert("takeProfit".to_owned(), json!(take));
        }
        let op = format!("modify:{id}");
        self.begin_op(&op)?;
        let answer = match self.write_request(payload::AMEND_ORDER, body, Expect::order(numeric)) {
            Ok(answer) => answer,
            Err(error) => {
                self.finish_op(&op, Some(&error));
                return Err(self.noted(&op, error));
            }
        };
        if let Err(error) = ensure_ok(&answer) {
            self.finish_op(&op, Some(&error));
            return Err(self.noted(&op, error));
        }
        self.finish_op(&op, None);
        if let Some(row) = self.snapshot.orders.iter_mut().find(|row| row.id == id) {
            row.price = patch.price.or(row.price);
            row.stop = effective_stop;
            row.take = effective_take;
            if let Some(lots) = patch.lots {
                row.lots = lots;
            }
        }
        Ok(())
    }

    fn cancel(&mut self, account: &str, id: &str) -> Result<(), BrokerError> {
        self.writable()?;
        self.own(account)?;
        let numeric = id.parse::<i64>().map_err(|_| BrokerError::UnknownOrder)?;
        let row = self
            .snapshot
            .orders
            .iter()
            .find(|row| row.id == id)
            .cloned()
            .ok_or(BrokerError::UnknownOrder)?;
        if row.status != OrderStatus::Working {
            return Err(BrokerError::Rejected(format!("order {id} is not working")));
        }
        let op = format!("cancel:{id}");
        self.begin_op(&op)?;
        let body = json!({ "ctidTraderAccountId": self.ctid(), "orderId": numeric });
        let answer = match self.write_request(payload::CANCEL_ORDER, body, Expect::order(numeric)) {
            Ok(answer) => answer,
            Err(error) => {
                self.finish_op(&op, Some(&error));
                return Err(self.noted(&op, error));
            }
        };
        if let Err(error) = ensure_ok(&answer) {
            self.finish_op(&op, Some(&error));
            return Err(self.noted(&op, error));
        }
        self.finish_op(&op, None);
        let order = answer.get("order").unwrap_or(&Value::Null);
        let ts = {
            let at = seconds(order.get("utcLastUpdateTimestamp"));
            if at > 0 {
                at
            } else {
                crate::now_seconds()
            }
        };
        if let Some(row) = self.snapshot.orders.iter_mut().find(|row| row.id == id) {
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
        let numeric = part
            .position_id
            .parse::<i64>()
            .map_err(|_| BrokerError::UnknownOrder)?;
        let open = self
            .snapshot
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
        let info = self
            .symbols
            .get(&Self::venue_symbol(&open.symbol))
            .cloned()
            .ok_or_else(|| {
                BrokerError::Rejected(format!(
                    "the venue does not list {}",
                    Self::venue_symbol(&open.symbol)
                ))
            })?;
        let op = format!("close:{}", part.position_id);
        self.begin_op(&op)?;
        let body = json!({
            "ctidTraderAccountId": self.ctid(),
            "positionId": numeric,
            "volume": volume_of(part.lots, info.lot_size)?,
        });
        let answer =
            match self.write_request(payload::CLOSE_POSITION, body, Expect::position(numeric)) {
                Ok(answer) => answer,
                Err(error) => {
                    self.finish_op(&op, Some(&error));
                    return Err(self.noted(&op, error));
                }
            };
        if let Err(error) = ensure_ok(&answer) {
            self.finish_op(&op, Some(&error));
            return Err(self.noted(&op, error));
        }
        self.finish_op(&op, None);
        let deal = answer.get("deal").unwrap_or(&Value::Null);
        let filled = match deal.get("filledVolume").and_then(Value::as_i64) {
            Some(volume) => lots_of(volume, info.lot_size)?.min(open.lots),
            None => part.lots,
        };
        let fully = (open.lots - filled).abs() < 1e-9;
        let price = deal
            .get("executionPrice")
            .and_then(Value::as_f64)
            .or_else(|| {
                answer
                    .get("position")
                    .and_then(|row| row.get("price"))
                    .and_then(Value::as_f64)
            });
        let ts = {
            let at = seconds(deal.get("executionTimestamp"));
            if at > 0 {
                at
            } else {
                crate::now_seconds()
            }
        };
        if let Some(index) = self
            .snapshot
            .positions
            .iter()
            .position(|row| row.id == part.position_id)
        {
            if fully {
                self.snapshot.positions.remove(index);
            } else if let Some(row) = self.snapshot.positions.get_mut(index) {
                row.lots = (row.lots - filled).max(0.0);
            }
        }
        let (commission, swap, costs_unknown) = close_costs(deal);
        self.events.push(BrokerEvent::Closed {
            position_id: part.position_id.clone(),
            price: priced(price, "a close"),
            lots: filled,
            reason: if fully {
                CloseReason::Full
            } else {
                CloseReason::Partial
            },
            gross: None,
            commission,
            swap,
            costs_unknown,
            ts,
        });
        Ok(())
    }

    fn events(&mut self) -> Vec<BrokerEvent> {
        std::mem::take(&mut self.events)
    }

    fn sync(&mut self, account: &str) -> Result<(), BrokerError> {
        self.own(account)?;
        let outcome = self.run(async {
            let mut session = self.connect().await?;
            let body = reconcile(&mut session)
                .await
                .map_err(BrokerError::Rejected)?;
            let trader = trader_of(&mut session).await;
            Ok((body, trader))
        });
        let (body, trader) = outcome?;
        let pending: Vec<Order> = self
            .snapshot
            .orders
            .iter()
            .filter(|row| row.status == OrderStatus::Unknown)
            .cloned()
            .collect();
        self.snapshot = snapshot_of(&body, &self.symbols, "ctrader:");
        for row in pending {
            if !self.snapshot.orders.iter().any(|existing| {
                existing.idempotency_key == row.idempotency_key
                    && existing.status == OrderStatus::Unknown
            }) {
                self.snapshot.orders.push(row);
            }
        }
        if let Some(trader) = trader {
            self.balance = balance_of(&trader, self.snapshot.margin_used);
        }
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
        let venue_key = broker_key(&key);
        let (intent, created_at) = self.unknown.get(&key).cloned().ok_or_else(|| {
            BrokerError::Rejected(format!("no unknown order with client id {key}"))
        })?;
        // 70.26 (2): start the deal history just before the stored order time
        // and read forward from there to now in pages. Both bounds allow for
        // venue clock skew, and the upper bound is taken after reconciliation.
        let from_ms = created_at
            .saturating_mul(1000)
            .saturating_sub(DEAL_LOOKBACK_MARGIN_MS);
        let outcome = self.run(async {
            let mut session = self.connect().await?;
            // 70.24 (5): reconcile first, then complete deal history, then the
            // balance. A fill-and-close between the reads is still in the
            // later deal history; an incomplete or malformed history refuses
            // instead of turning the order into not delivered.
            let body = reconcile(&mut session)
                .await
                .map_err(BrokerError::Rejected)?;
            let to_ms = clock_ms()
                .saturating_add(DEAL_LOOKBACK_MARGIN_MS)
                .min(DEAL_LIST_MAX_MS);
            let deals = deal_history(&mut session, from_ms, to_ms)
                .await
                .map_err(|reason| {
                    BrokerError::Rejected(format!(
                        "could not read deal history for client id {key}: {reason}"
                    ))
                })?;
            let trader = trader_strict(&mut session).await.map_err(|reason| {
                BrokerError::Rejected(format!(
                    "could not refresh the balance for client id {key}: {reason}"
                ))
            })?;
            Ok((body, deals, trader))
        });
        let (body, deals, trader) = outcome?;
        let fresh = snapshot_of(&body, &self.symbols, "ctrader:");
        let balance = balance_of(&trader, fresh.margin_used).ok_or_else(|| {
            BrokerError::Rejected(format!("could not read the balance for client id {key}"))
        })?;
        let key_deals: Vec<&Value> = deals
            .iter()
            .filter(|deal| {
                ["label", "clientOrderId"].iter().any(|field| {
                    deal.get(*field).and_then(Value::as_str) == Some(venue_key.as_str())
                })
            })
            .collect();
        let mut filled_deals: Vec<&Value> = Vec::new();
        let mut rejected_deals: Vec<&Value> = Vec::new();
        for deal in &key_deals {
            match deal.get("dealStatus").and_then(Value::as_i64) {
                Some(proto::DEAL_FILLED | proto::DEAL_PARTIALLY_FILLED) => filled_deals.push(*deal),
                Some(
                    proto::DEAL_REJECTED
                    | proto::DEAL_INTERNALLY_REJECTED
                    | proto::DEAL_ERROR
                    | proto::DEAL_MISSED,
                ) => rejected_deals.push(*deal),
                _ => {
                    return Err(BrokerError::Rejected(format!(
                        "deal history for client id {key} has a deal without a valid status"
                    )))
                }
            }
        }
        let opening_deals: Vec<&Value> = filled_deals
            .iter()
            .copied()
            .filter(|deal| deal.get("closePositionDetail").is_none())
            .collect();
        let order_match = body
            .get("order")
            .and_then(Value::as_array)
            .and_then(|rows| {
                rows.iter().find(|row| {
                    row.get("clientOrderId").and_then(Value::as_str) == Some(venue_key.as_str())
                })
            })
            .cloned();
        let position_match = body
            .get("position")
            .and_then(Value::as_array)
            .and_then(|rows| {
                rows.iter().find(|row| {
                    row.get("tradeData")
                        .and_then(|trade| trade.get("clientOrderId").or_else(|| trade.get("label")))
                        .and_then(Value::as_str)
                        == Some(venue_key.as_str())
                })
            })
            .cloned();
        let mut position_ids: HashSet<i64> = HashSet::new();
        if let Some(id) = position_match
            .as_ref()
            .and_then(|row| row.get("positionId"))
            .and_then(Value::as_i64)
        {
            position_ids.insert(id);
        }
        for deal in &filled_deals {
            if let Some(id) = deal.get("positionId").and_then(Value::as_i64) {
                position_ids.insert(id);
            }
        }
        let closing_deals: Vec<&Value> = deals
            .iter()
            .filter(|deal| {
                let filled = matches!(
                    deal.get("dealStatus").and_then(Value::as_i64),
                    Some(proto::DEAL_FILLED | proto::DEAL_PARTIALLY_FILLED)
                );
                let position_id = deal.get("positionId").and_then(Value::as_i64);
                filled
                    && deal.get("closePositionDetail").is_some()
                    && (["label", "clientOrderId"].iter().any(|field| {
                        deal.get(*field).and_then(Value::as_str) == Some(venue_key.as_str())
                    }) || position_id.is_some_and(|id| position_ids.contains(&id)))
            })
            .collect();
        let deal_position_id = filled_deals
            .first()
            .and_then(|deal| deal.get("positionId"))
            .and_then(Value::as_i64);
        let deal_order_id = filled_deals
            .first()
            .or_else(|| key_deals.first())
            .and_then(|deal| deal.get("orderId"))
            .and_then(Value::as_i64);
        match resolution {
            UnknownResolution::Adopted => {
                if order_match.is_none() && position_match.is_none() && key_deals.is_empty() {
                    return Err(BrokerError::Rejected(format!(
                        "the venue has no order, position or deal with client id {key}"
                    )));
                }
                let position_id = position_match
                    .as_ref()
                    .and_then(|row| row.get("positionId"))
                    .and_then(Value::as_i64)
                    .map(|id| id.to_string())
                    .or_else(|| deal_position_id.map(|id| id.to_string()));
                let order_id = order_match
                    .as_ref()
                    .and_then(|row| row.get("orderId"))
                    .and_then(Value::as_i64)
                    .map(|id| id.to_string())
                    .or_else(|| deal_order_id.map(|id| id.to_string()))
                    .or_else(|| position_id.clone())
                    .unwrap_or_else(|| key.clone());
                let order_status = order_match
                    .as_ref()
                    .and_then(|row| row.get("orderStatus"))
                    .and_then(Value::as_i64);
                let status = if position_match.is_some()
                    || order_status == Some(proto::STATUS_FILLED)
                    || !filled_deals.is_empty()
                {
                    OrderStatus::Filled
                } else if order_status == Some(proto::STATUS_CANCELLED) {
                    OrderStatus::Cancelled
                } else if order_status == Some(proto::STATUS_REJECTED) || !rejected_deals.is_empty()
                {
                    OrderStatus::Rejected
                } else {
                    OrderStatus::Working
                };
                let fresh_order = order_id.parse::<i64>().ok().and_then(|id| {
                    fresh
                        .orders
                        .iter()
                        .find(|order| order.id == id.to_string())
                        .cloned()
                });
                let mut adopted_position = position_id.as_ref().and_then(|id| {
                    fresh
                        .positions
                        .iter()
                        .find(|position| &position.id == id)
                        .cloned()
                });
                // A netting account merges a second order into the existing
                // symbol position, whose client id is the older order's. The
                // filled order still names the fill; take the merged position
                // as the adopted side.
                if adopted_position.is_none() && status == OrderStatus::Filled {
                    if let Some(order) = &fresh_order {
                        adopted_position = fresh
                            .positions
                            .iter()
                            .find(|position| {
                                position.symbol == order.symbol
                                    && position.side == order.side
                                    && position.lots + 1e-9 >= order.lots
                            })
                            .cloned();
                    }
                }
                let opening_events = !opening_deals.is_empty() || !closing_deals.is_empty();
                let events = if opening_events {
                    self.deal_events(&opening_deals, &closing_deals)?
                } else if let Some(position) = adopted_position.clone() {
                    let (symbol, side, lots) = match &fresh_order {
                        Some(order) => (order.symbol.clone(), order.side, order.lots),
                        None => (position.symbol.clone(), position.side, position.lots),
                    };
                    vec![BrokerEvent::Filled {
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
                    }]
                } else {
                    Vec::new()
                };
                let filled_price = (status == OrderStatus::Filled).then(|| {
                    adopted_position
                        .as_ref()
                        .map(|position| position.entry)
                        .or_else(|| {
                            opening_deals
                                .first()
                                .or_else(|| filled_deals.first())
                                .and_then(|deal| deal.get("executionPrice"))
                                .and_then(Value::as_f64)
                        })
                        .unwrap_or_default()
                });
                let pending: Vec<Order> = self
                    .snapshot
                    .orders
                    .iter()
                    .filter(|row| row.status == OrderStatus::Unknown && row.idempotency_key != key)
                    .cloned()
                    .collect();
                self.snapshot = fresh;
                for row in pending {
                    if !self.snapshot.orders.iter().any(|existing| {
                        existing.idempotency_key == row.idempotency_key
                            && existing.status == OrderStatus::Unknown
                    }) {
                        self.snapshot.orders.push(row);
                    }
                }
                self.balance = Some(balance);
                self.unknown.remove(&key);
                self.events.extend(events);
                let ack = PlaceAck {
                    order_id,
                    status,
                    filled_price,
                    filled_lots: None,
                    position_id: None,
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
                if order_match.is_some() || position_match.is_some() || !key_deals.is_empty() {
                    return Err(BrokerError::Rejected(format!(
                        "the venue holds client id {key}; adopt it instead"
                    )));
                }
                let pending: Vec<Order> = self
                    .snapshot
                    .orders
                    .iter()
                    .filter(|row| row.status == OrderStatus::Unknown && row.idempotency_key != key)
                    .cloned()
                    .collect();
                self.snapshot = fresh;
                for row in pending {
                    if !self.snapshot.orders.iter().any(|existing| {
                        existing.idempotency_key == row.idempotency_key
                            && existing.status == OrderStatus::Unknown
                    }) {
                        self.snapshot.orders.push(row);
                    }
                }
                self.balance = Some(balance);
                self.unknown.remove(&key);
                if let Err(error) = self.delete_stored(&key) {
                    tracing::warn!(?error, key, "could not clear not-delivered order");
                }
                Ok(())
            }
        }
    }

    fn on_tick(&mut self, _symbol: &str, _bid: f64, _ask: f64) {
        // The venue prices its own orders: nothing fills here.
    }
}

/// The `2106` body. Order prices go over as absolute doubles, as the proto
/// declares them (`limitPrice`/`stopPrice`/`stopLoss`/`takeProfit` — unlike
/// spot and trendbar prices, which are fixed-point); the volume is the
/// symbol's own cents, one lot to `lotSize`.
///
/// Protection is never in this body: `ProtoOANewOrderReq.stopLoss` is not
/// supported on a market order, so [`protection_payload`] sets it on the
/// position instead, and a pending order takes it because it has a price.
pub fn order_payload(
    account: i64,
    info: &SymbolInfo,
    intent: &OrderIntent,
    key: &str,
) -> Result<Value, BrokerError> {
    let mut body = json!({
        "ctidTraderAccountId": account,
        "symbolId": info.symbol_id,
        "orderType": match intent.kind {
            OrderType::Market => proto::MARKET,
            OrderType::Limit => proto::LIMIT,
            OrderType::Stop => proto::STOP,
        },
        "tradeSide": match intent.side {
            Side::Buy => proto::BUY,
            Side::Sell => proto::SELL,
        },
        "volume": volume_of(intent.lots, info.lot_size)?,
        "clientOrderId": key,
        // Deals do not carry `clientOrderId`; they echo the order's `label`.
        // Both carry the idempotency key so a closed fill can still be found.
        "label": key,
    });
    let object = body.as_object_mut().expect("object");
    match intent.kind {
        OrderType::Market => {}
        OrderType::Limit => {
            let price = intent
                .price
                .ok_or_else(|| BrokerError::Rejected("a limit order needs a price".to_owned()))?;
            object.insert("limitPrice".to_owned(), json!(price));
            if let Some(stop) = intent.stop {
                object.insert("stopLoss".to_owned(), json!(stop));
            }
            if let Some(take) = intent.take {
                object.insert("takeProfit".to_owned(), json!(take));
            }
        }
        OrderType::Stop => {
            let price = intent
                .price
                .ok_or_else(|| BrokerError::Rejected("a stop order needs a price".to_owned()))?;
            object.insert("stopPrice".to_owned(), json!(price));
            if let Some(stop) = intent.stop {
                object.insert("stopLoss".to_owned(), json!(stop));
            }
            if let Some(take) = intent.take {
                object.insert("takeProfit".to_owned(), json!(take));
            }
        }
    }
    Ok(body)
}

/// The `2110` body: a filled market order's stop and take, set on the position
/// it opened.
pub fn protection_payload(account: i64, position: i64, intent: &OrderIntent) -> Value {
    let mut body = json!({ "ctidTraderAccountId": account, "positionId": position });
    let object = body.as_object_mut().expect("object");
    if let Some(stop) = intent.stop {
        object.insert("stopLoss".to_owned(), json!(stop));
    }
    if let Some(take) = intent.take {
        object.insert("takeProfit".to_owned(), json!(take));
    }
    body
}

/// Lots → the venue's cents: one lot is `lotSize` cents.
pub fn volume_of(lots: f64, lot_size: i64) -> Result<i64, BrokerError> {
    if !lots.is_finite() || lots <= 0.0 {
        return Err(BrokerError::Rejected("`lots` must be positive".to_owned()));
    }
    if lot_size <= 0 {
        return Err(BrokerError::Rejected(
            "the venue did not send a lot size for this symbol".to_owned(),
        ));
    }
    let volume = (lots * lot_size as f64).round();
    if volume < 1.0 || volume > i64::MAX as f64 {
        return Err(BrokerError::Rejected(
            "the volume is outside what the venue takes".to_owned(),
        ));
    }
    Ok(volume as i64)
}

fn lots_of(volume: i64, lot_size: i64) -> Result<f64, BrokerError> {
    if lot_size <= 0 {
        return Err(BrokerError::Rejected(
            "the venue did not send a lot size for this symbol".to_owned(),
        ));
    }
    Ok(volume as f64 / lot_size as f64)
}

/// `2121` → `2122`: the trader row, for the balance and the account type.
async fn trader_of(session: &mut Session) -> Option<Value> {
    trader_strict(session).await.ok()
}

/// The same refresh where a failure must refuse rather than silently keep a
/// stale balance.
async fn trader_strict(session: &mut Session) -> Result<Value, String> {
    let account = session.account.ctid_trader_account_id;
    let body = session
        .connection
        .request(
            payload::TRADER,
            payload::TRADER_RES,
            json!({ "ctidTraderAccountId": account }),
        )
        .await
        .map_err(|error| message(&error))?;
    body.get("trader")
        .cloned()
        .ok_or_else(|| "the venue answered 2121 without a trader".to_owned())
}

/// `2112` → `2113`: the deposit currency's name, by the trader's asset id.
async fn currency_of(session: &mut Session, trader: &Value) -> Option<String> {
    let deposit = trader.get("depositAssetId")?.as_i64()?;
    let account = session.account.ctid_trader_account_id;
    let body = session
        .connection
        .request(
            payload::ASSET_LIST,
            payload::ASSET_LIST_RES,
            json!({ "ctidTraderAccountId": account }),
        )
        .await
        .ok()?;
    body.get("asset")?
        .as_array()?
        .iter()
        .find(|asset| asset.get("assetId").and_then(Value::as_i64) == Some(deposit))
        .and_then(|asset| asset.get("name"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// The trader row's balance. `moneyDigits` is the scale of every money field on
/// it. There is no `usedMargin` on `ProtoOATrader`: the positions carry it, and
/// [`snapshot_of`] says what they total.
fn balance_of(trader: &Value, margin_used: f64) -> Option<Balance> {
    let balance = money(trader.get("balance"), digits(trader))?;
    Some(Balance {
        balance,
        // Floating profit is the feed's, not this message's: equity is the
        // deposit balance here.
        equity: balance,
        margin_used,
        free_margin: balance - margin_used,
        // The venue's book is not in the paper broker's map: every position
        // here is valued in the account's own currency.
        unpriced: Vec::new(),
    })
}

/// `2124` → `2125`: the venue's own positions and working orders.
async fn reconcile(session: &mut Session) -> Result<Value, String> {
    let account = session.account.ctid_trader_account_id;
    session
        .connection
        .request(
            payload::RECONCILE,
            payload::RECONCILE_RES,
            json!({ "ctidTraderAccountId": account }),
        )
        .await
        .map_err(|error| message(&error))
}

/// The largest deal-history page asked for in one resolution.
const DEAL_PAGE_ROWS: i64 = 1_000;
/// The largest `toTimestamp` the deal list takes (19 Jan 2038, in ms).
const DEAL_LIST_MAX_MS: i64 = 2_147_483_646_000;
/// Clock skew allowance before the order's stored creation time.
const DEAL_LOOKBACK_MARGIN_MS: i64 = 5 * 60 * 1000;
/// A ceiling on pages so a venue that never clears `hasMore` cannot loop.
const DEAL_MAX_PAGES: usize = 10_000;

fn clock_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or_else(|_| crate::now_seconds().saturating_mul(1000))
}

/// `2133` → `2134`: the account's execution deals from the order's stored
/// creation time (minus a margin) to now, page by page until `hasMore` is
/// false. A page that cannot be read or cannot advance refuses rather than
/// treating a partial history as proof that a key has no deals.
async fn deal_history(
    session: &mut Session,
    from_ms: i64,
    to_ms: i64,
) -> Result<Vec<Value>, String> {
    let account = session.account.ctid_trader_account_id;
    let mut cursor = from_ms.clamp(0, to_ms);
    let mut seen: HashSet<i64> = HashSet::new();
    let mut deals: Vec<Value> = Vec::new();
    for _ in 0..DEAL_MAX_PAGES {
        let body = session
            .connection
            .request(
                payload::DEAL_LIST,
                payload::DEAL_LIST_RES,
                json!({
                    "ctidTraderAccountId": account,
                    "fromTimestamp": cursor,
                    "toTimestamp": to_ms,
                    "maxRows": DEAL_PAGE_ROWS,
                }),
            )
            .await
            .map_err(|error| message(&error))?;
        let has_more = body
            .get("hasMore")
            .and_then(Value::as_bool)
            .ok_or_else(|| "deal history response did not say hasMore".to_owned())?;
        let page: &[Value] = match body.get("deal") {
            Some(Value::Array(rows)) => rows,
            Some(_) => return Err("deal history response has a malformed deal list".to_owned()),
            None => &[],
        };
        for deal in page {
            validate_deal(deal)?;
        }
        let mut newest = cursor;
        let mut added = 0usize;
        for deal in page {
            let ts = deal
                .get("executionTimestamp")
                .and_then(Value::as_i64)
                .ok_or_else(|| "deal history row has no numeric executionTimestamp".to_owned())?;
            newest = newest.max(ts);
            let id = deal
                .get("dealId")
                .and_then(Value::as_i64)
                .ok_or_else(|| "deal history row has no numeric dealId".to_owned())?;
            if seen.insert(id) {
                deals.push(deal.clone());
                added += 1;
            }
        }
        if !has_more {
            return Ok(deals);
        }
        if page.is_empty() || added == 0 {
            return Err(
                "deal history is incomplete (hasMore is true but the page did not advance)"
                    .to_owned(),
            );
        }
        // A page can add only deals sharing the cursor millisecond; keeping
        // the cursor there still progresses through their ids, bounded by the
        // page limit below.
        cursor = newest;
    }
    Err("deal history is incomplete (page limit reached)".to_owned())
}

/// A deal row must carry the fields resolution reads, including an explicit
/// `ProtoOADealStatus`; missing or unknown values are malformed history.
fn validate_deal(deal: &Value) -> Result<(), String> {
    if !deal.is_object() {
        return Err("deal history row is not an object".to_owned());
    }
    for field in [
        "dealId",
        "orderId",
        "positionId",
        "volume",
        "filledVolume",
        "symbolId",
        "executionTimestamp",
        "tradeSide",
    ] {
        deal.get(field)
            .and_then(Value::as_i64)
            .ok_or_else(|| format!("deal history row has no numeric {field}"))?;
    }
    let side = deal
        .get("tradeSide")
        .and_then(Value::as_i64)
        .unwrap_or_default();
    if side != proto::BUY && side != proto::SELL {
        return Err(format!("deal history row has an unknown trade side {side}"));
    }
    let status = deal
        .get("dealStatus")
        .and_then(Value::as_i64)
        .ok_or_else(|| "deal history row has no numeric dealStatus".to_owned())?;
    if !(proto::DEAL_FILLED..=proto::DEAL_MISSED).contains(&status) {
        return Err(format!(
            "deal history row has an unknown deal status {status}"
        ));
    }
    if let Some(detail) = deal.get("closePositionDetail") {
        if !detail.is_object() {
            return Err("deal history row has a malformed closePositionDetail".to_owned());
        }
        if detail.get("entryPrice").and_then(Value::as_f64).is_none() {
            return Err("closing deal has no entryPrice".to_owned());
        }
        for field in ["grossProfit", "swap", "commission"] {
            if detail.get(field).and_then(Value::as_i64).is_none() {
                return Err(format!("closing deal has no numeric {field}"));
            }
        }
    }
    Ok(())
}

/// One `2125` answer as the trait's rows. Pure, so the mapping is tested
/// without a socket.
fn snapshot_of(body: &Value, symbols: &HashMap<String, SymbolInfo>, prefix: &str) -> Snapshot {
    let by_id: HashMap<i64, &SymbolInfo> = symbols
        .values()
        .map(|info| (info.symbol_id, info))
        .collect();
    let mut margin_used = 0.0;
    let positions = body
        .get("position")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|row| {
                    let trade = row.get("tradeData")?;
                    let info = by_id.get(&trade.get("symbolId")?.as_i64()?)?;
                    margin_used += money(row.get("usedMargin"), digits(row)).unwrap_or(0.0);
                    Some(Position {
                        id: row.get("positionId")?.as_i64()?.to_string(),
                        // The terminal's own id, so the ledger and the order
                        // event name one instrument.
                        symbol: format!("{prefix}{}", info.native()),
                        side: side_of(trade.get("tradeSide")?.as_i64()?)?,
                        lots: lots_of(trade.get("volume")?.as_i64()?, info.lot_size).ok()?,
                        entry: row.get("price").and_then(Value::as_f64).unwrap_or_default(),
                        stop: row.get("stopLoss").and_then(Value::as_f64),
                        take: row.get("takeProfit").and_then(Value::as_f64),
                        opened_at: seconds(trade.get("openTimestamp")),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let orders = body
        .get("order")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|row| {
                    let trade = row.get("tradeData")?;
                    let info = by_id.get(&trade.get("symbolId")?.as_i64()?)?;
                    let state = row.get("orderStatus").and_then(Value::as_i64)?;
                    // What is left to fill, not what was asked for.
                    let volume = trade.get("volume")?.as_i64()?
                        - row
                            .get("executedVolume")
                            .and_then(Value::as_i64)
                            .unwrap_or(0);
                    let kind = match row.get("orderType").and_then(Value::as_i64)? {
                        proto::LIMIT => OrderType::Limit,
                        proto::STOP => OrderType::Stop,
                        _ => OrderType::Market,
                    };
                    let price = match kind {
                        OrderType::Stop => row.get("stopPrice"),
                        _ => row.get("limitPrice"),
                    }
                    .and_then(Value::as_f64);
                    Some(Order {
                        id: row.get("orderId")?.as_i64()?.to_string(),
                        symbol: format!("{prefix}{}", info.native()),
                        side: side_of(trade.get("tradeSide")?.as_i64()?)?,
                        kind,
                        lots: lots_of(volume, info.lot_size).ok()?,
                        price,
                        stop: row.get("stopLoss").and_then(Value::as_f64),
                        take: row.get("takeProfit").and_then(Value::as_f64),
                        status: match state {
                            proto::STATUS_FILLED => OrderStatus::Filled,
                            proto::STATUS_REJECTED => OrderStatus::Rejected,
                            proto::STATUS_EXPIRED | proto::STATUS_CANCELLED => {
                                OrderStatus::Cancelled
                            }
                            _ => OrderStatus::Working,
                        },
                        created_at: seconds(trade.get("openTimestamp")),
                        filled_at: (state == proto::STATUS_FILLED)
                            .then(|| seconds(row.get("utcLastUpdateTimestamp"))),
                        idempotency_key: row
                            .get("clientOrderId")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Snapshot {
        positions,
        orders,
        margin_used,
    }
}

/// An execution event with an error code, or an amend/cancel the venue
/// refused.
fn broker_reason(error: &BrokerError) -> String {
    match error {
        BrokerError::Rejected(reason)
        | BrokerError::ReadOnly(reason)
        | BrokerError::Auth(reason)
        | BrokerError::UnknownOutcome(reason) => reason.clone(),
        other => format!("{other:?}"),
    }
}

fn ensure_ok(answer: &Value) -> Result<(), BrokerError> {
    if let Some(code) = answer.get("errorCode").and_then(Value::as_str) {
        let description = answer
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or_default();
        return Err(BrokerError::Rejected(format!("{code}: {description}")));
    }
    match answer.get("executionType").and_then(Value::as_i64) {
        Some(proto::REJECTED | proto::CANCEL_REJECTED) => Err(BrokerError::Rejected(
            "the venue rejected the request".to_owned(),
        )),
        _ => Ok(()),
    }
}

fn execution_of(answer: &Value) -> i64 {
    answer
        .get("executionType")
        .and_then(Value::as_i64)
        .unwrap_or(0)
}

/// The position an execution event touched: the one it opened, or the deal's.
fn position_id_of(answer: &Value) -> Option<i64> {
    answer
        .get("position")
        .and_then(|row| row.get("positionId"))
        .and_then(Value::as_i64)
        .or_else(|| {
            answer
                .get("deal")
                .and_then(|row| row.get("positionId"))
                .and_then(Value::as_i64)
        })
}

fn side_of(value: i64) -> Option<Side> {
    match value {
        proto::BUY => Some(Side::Buy),
        proto::SELL => Some(Side::Sell),
        _ => None,
    }
}

/// Milliseconds on the wire, seconds in the terminal.
fn seconds(value: Option<&Value>) -> i64 {
    value
        .and_then(Value::as_i64)
        .map_or(0, |millis| millis / 1000)
}

fn deal_i64(deal: &Value, field: &str) -> Result<i64, BrokerError> {
    deal.get(field)
        .and_then(Value::as_i64)
        .ok_or_else(|| BrokerError::Rejected(format!("a deal in history has no numeric {field}")))
}

fn deal_seconds(deal: &Value) -> i64 {
    seconds(deal.get("executionTimestamp")).max(1)
}

fn opening_lots(deal: &Value, info: &SymbolInfo) -> Result<f64, BrokerError> {
    let volume = deal
        .get("filledVolume")
        .and_then(Value::as_i64)
        .filter(|volume| *volume > 0)
        .or_else(|| {
            deal.get("volume")
                .and_then(Value::as_i64)
                .filter(|volume| *volume > 0)
        })
        .ok_or_else(|| BrokerError::Rejected("an opening deal has no filled volume".to_owned()))?;
    lots_of(volume, info.lot_size)
}

fn closing_lots(deal: &Value, info: &SymbolInfo) -> Result<f64, BrokerError> {
    let detail = deal
        .get("closePositionDetail")
        .and_then(Value::as_object)
        .ok_or_else(|| BrokerError::Rejected("a closing deal has no close detail".to_owned()))?;
    let volume = detail
        .get("closedVolume")
        .and_then(Value::as_i64)
        .filter(|volume| *volume > 0)
        .or_else(|| {
            deal.get("filledVolume")
                .and_then(Value::as_i64)
                .filter(|volume| *volume > 0)
        })
        .or_else(|| {
            deal.get("volume")
                .and_then(Value::as_i64)
                .filter(|volume| *volume > 0)
        })
        .ok_or_else(|| BrokerError::Rejected("a closing deal has no closed volume".to_owned()))?;
    lots_of(volume, info.lot_size)
}

/// `moneyDigits` on a message: the scale of its money fields.
fn digits(value: &Value) -> u64 {
    value
        .get("moneyDigits")
        .and_then(Value::as_u64)
        .unwrap_or(0)
}

/// An integer money field, scaled by the message's own `moneyDigits`.
fn money(value: Option<&Value>, digits: u64) -> Option<f64> {
    let raw = value.and_then(Value::as_i64)?;
    Some(raw as f64 / 10_f64.powi(digits as i32))
}

/// An entry's commission: the venue sends a signed balance delta (a charge is
/// negative, a rebate positive); our convention is the opposite, positive being
/// a cost. A deal that does not carry the field is unknown, never a free fill
/// (70.17).
fn fill_commission(deal: &Value) -> (f64, bool) {
    let raw = money(deal.get("commission"), digits(deal));
    (-raw.unwrap_or(0.0), raw.is_none())
}

/// A closing deal's costs as `(commission, swap, unknown)`, positive being a
/// cost. Both live in `closePositionDetail` with that message's `moneyDigits`;
/// they are signed balance deltas there (charge negative, rebate positive), so
/// both are negated for our convention. A field the venue left out makes the
/// trade's costs unknown (70.17).
fn close_costs(deal: &Value) -> (f64, f64, bool) {
    let detail = deal.get("closePositionDetail");
    let scale = detail.map_or_else(|| digits(deal), digits);
    let commission = detail
        .and_then(|detail| detail.get("commission"))
        .or_else(|| deal.get("commission"))
        .and_then(|raw| money(Some(raw), scale));
    let swap = detail
        .and_then(|detail| detail.get("swap"))
        .and_then(|raw| money(Some(raw), scale));
    (
        -commission.unwrap_or(0.0),
        -swap.unwrap_or(0.0),
        commission.is_none() || swap.is_none(),
    )
}

/// A price the venue should have sent. A fill without one is not a price of
/// zero: it is logged and left at zero only so the event's shape holds.
fn priced(price: Option<f64>, what: &str) -> f64 {
    match price {
        Some(price) => price,
        None => {
            tracing::warn!(%what, "the venue reported an execution without a price");
            0.0
        }
    }
}

/// A refusal on the wire as the trait's error. The text is the venue's own
/// code and description, never a credential.
fn refusal(error: Error) -> BrokerError {
    match error {
        Error::BadCredential(_) | Error::Reauthorize(_) | Error::NoAccount(_) => {
            BrokerError::Auth(message(&error))
        }
        other => BrokerError::Rejected(message(&other)),
    }
}

/// Opening the adapter is a handshake, not an order: an auth failure must map
/// to the route's `broker_auth`, not a generic bad request.
fn open_error(error: Error) -> BrokerError {
    refusal(error)
}

/// A failed write or a lost answer. Only the venue's own refusal or an auth
/// error is definite; a timeout, a reset socket or a garbled frame leave the
/// order's fate unknown, so the caller must look before retrying.
fn write_error(error: Error) -> BrokerError {
    match error {
        Error::Refused { .. } => BrokerError::Rejected(message(&error)),
        Error::BadCredential(_) | Error::Reauthorize(_) | Error::NoAccount(_) => {
            BrokerError::Auth(message(&error))
        }
        other => BrokerError::UnknownOutcome(message(&other)),
    }
}

/// The request went out and its answer did not come back.
fn lost(error: Error) -> BrokerError {
    write_error(error)
}

fn message(error: &Error) -> String {
    match error {
        Error::Refused { code, description } => format!("{code}: {description}"),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info() -> SymbolInfo {
        SymbolInfo {
            symbol_id: 1,
            name: "EUR/USD".to_owned(),
            digits: 5,
            lot_size: 10_000_000,
            ..SymbolInfo::default()
        }
    }

    fn intent(kind: OrderType) -> OrderIntent {
        OrderIntent {
            symbol: "ctrader:EURUSD".to_owned(),
            side: Side::Buy,
            kind,
            lots: 0.5,
            price: Some(1.0955),
            stop: Some(1.09),
            take: Some(1.10),
        }
    }

    /// 57.1: lots become the venue's cents, one lot to `lotSize`.
    #[test]
    fn volume_is_the_symbols_own_cents() {
        assert_eq!(volume_of(1.0, 10_000_000).expect("volume"), 10_000_000);
        assert_eq!(volume_of(0.01, 10_000_000).expect("volume"), 100_000);
        assert_eq!(volume_of(0.37, 100_000).expect("volume"), 37_000);
        assert!(volume_of(0.0, 10_000_000).is_err());
        assert!(volume_of(f64::NAN, 10_000_000).is_err());
        assert!(volume_of(1.0, 0).is_err());
    }

    /// The request carries the key, the side, the volume and only the price
    /// its own kind takes. A market order carries no protection — the proto
    /// refuses it there.
    #[test]
    fn a_market_order_carries_no_price_and_no_protection() {
        let body = order_payload(4242, &info(), &intent(OrderType::Market), "key-1").expect("body");
        assert_eq!(body["ctidTraderAccountId"], json!(4242));
        assert_eq!(body["symbolId"], json!(1));
        assert_eq!(body["orderType"], json!(1));
        assert_eq!(body["tradeSide"], json!(1));
        assert_eq!(body["volume"], json!(5_000_000));
        assert_eq!(body["clientOrderId"], json!("key-1"));
        assert!(body.get("limitPrice").is_none());
        assert!(body.get("stopPrice").is_none());
        assert!(body.get("stopLoss").is_none());
        assert!(body.get("takeProfit").is_none());

        let limit = order_payload(4242, &info(), &intent(OrderType::Limit), "key-2").expect("body");
        assert_eq!(limit["limitPrice"], json!(1.0955));
        assert_eq!(limit["stopLoss"], json!(1.09));
        assert_eq!(limit["takeProfit"], json!(1.10));
        let stop = order_payload(4242, &info(), &intent(OrderType::Stop), "key-3").expect("body");
        assert_eq!(stop["stopPrice"], json!(1.0955));

        let mut without = intent(OrderType::Limit);
        without.price = None;
        assert!(order_payload(4242, &info(), &without, "key").is_err());

        // The protection follows the fill on the position it opened.
        let fix = protection_payload(4242, 9100, &intent(OrderType::Market));
        assert_eq!(fix["ctidTraderAccountId"], json!(4242));
        assert_eq!(fix["positionId"], json!(9100));
        assert_eq!(fix["stopLoss"], json!(1.09));
        assert_eq!(fix["takeProfit"], json!(1.10));
        assert!(fix.get("volume").is_none());
    }

    /// The `2125` answer maps to the trait's rows: the terminal symbol, the
    /// lots out of the symbol's cents, the status, the key it was sent with,
    /// and the margin the positions report.
    #[test]
    fn the_reconcile_answer_maps_to_positions_and_orders() {
        let mut symbols = HashMap::new();
        symbols.insert("EURUSD".to_owned(), info());
        let body = json!({
            "position": [{
                "positionId": 9001,
                "tradeData": { "symbolId": 1, "volume": 5_000_000, "tradeSide": 1, "openTimestamp": 1_700_000_000_000i64 },
                "positionStatus": 1,
                "price": 1.09,
                "stopLoss": 1.08,
                "takeProfit": 1.11,
                "usedMargin": 1250,
                "moneyDigits": 2
            }],
            "order": [{
                "orderId": 7001,
                "tradeData": { "symbolId": 1, "volume": 1_000_000, "tradeSide": 2 },
                "orderType": 2,
                "orderStatus": 1,
                "limitPrice": 1.12,
                "clientOrderId": "key-9"
            }]
        });
        let snapshot = snapshot_of(&body, &symbols, "ctrader:");
        assert_eq!(snapshot.positions.len(), 1);
        let position = &snapshot.positions[0];
        assert_eq!(position.id, "9001");
        assert_eq!(position.symbol, "ctrader:EURUSD");
        assert_eq!(position.side, Side::Buy);
        assert_eq!(position.lots, 0.5);
        assert_eq!(position.opened_at, 1_700_000_000);
        assert_eq!(snapshot.margin_used, 12.5);
        assert_eq!(snapshot.orders[0].lots, 0.1);
        assert_eq!(snapshot.orders[0].symbol, "ctrader:EURUSD");
        assert_eq!(snapshot.orders[0].side, Side::Sell);
        assert_eq!(snapshot.orders[0].status, OrderStatus::Working);
        assert_eq!(snapshot.orders[0].idempotency_key, "key-9");
    }

    /// A refusal keeps the venue's code and description, and no fill is
    /// invented.
    #[test]
    fn a_refusal_is_an_error_that_names_the_venues_code() {
        // `errorCode` is the proto's string enum, not a number.
        let body = json!({
            "errorCode": "MARKET_CLOSED",
            "description": "the market is closed"
        });
        assert_eq!(
            ensure_ok(&body),
            Err(BrokerError::Rejected(
                "MARKET_CLOSED: the market is closed".to_owned()
            ))
        );
        let rejected = json!({ "executionType": proto::REJECTED });
        assert!(ensure_ok(&rejected).is_err());
        assert!(ensure_ok(&json!({ "executionType": proto::FILLED })).is_ok());
    }

    /// The terminal's symbol, whatever prefix the row carries.
    #[test]
    fn the_terminal_symbol_maps_to_the_venues_name() {
        assert_eq!(CtraderBroker::venue_symbol("ctrader:EURUSD"), "EURUSD");
        assert_eq!(
            CtraderBroker::venue_symbol("ctrader.darwinex:XAUUSD"),
            "XAUUSD"
        );
        assert_eq!(CtraderBroker::venue_symbol("EUR/USD"), "EURUSD");
    }
}

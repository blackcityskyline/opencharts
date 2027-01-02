//! 50.1 — cTrader credentials in the account store, against a fake venue.
//!
//! The fake pins the handshake order from docs/CTRADER.md, answers the account
//! list, and refuses a stale token once so the in-protocol refresh runs. Four
//! claims: a created account tests and lists the fake's accounts, a refreshed
//! pair is persisted and used on the next start, no response/log/audit line
//! carries a secret or a token, and the environment seeds only when no
//! `ctrader` row exists.

mod support;
use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use support::{call, request, text, Logs};

use axum::{
    body::Body,
    http::{header, Method, Request, StatusCode},
    response::Response,
};
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::Message;
#[path = "../../oc-core/tests/support/broker_contract.rs"]
mod broker_contract;

use ocd::{accounts, db, secrets::SecretStore, sources, AppState};
use serde_json::{json, Map, Value};

const ACCESS: &str = "tok-LIVE-SECRET-7fa2";
const REFRESH: &str = "ref-LIVE-SECRET-9c31";
const CLIENT_SECRET: &str = "cli-LIVE-SECRET-2b88";
const FRESH_ACCESS: &str = "tok-FRESH-55de";
const FRESH_REFRESH: &str = "ref-FRESH-81aa";

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_millis() as i64
}

async fn login(state: &AppState) -> String {
    let response = support::login_response(state).await;
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    support::session_cookie(&response)
}

async fn state() -> (AppState, Arc<SecretStore>) {
    let pool = db::open_memory().await.expect("db");
    let store = Arc::new(SecretStore::for_tests([9_u8; 32], pool.clone()));
    let state = AppState::new(pool, "secret").with_secrets(Some(store.clone()));
    (state, store)
}

/// A small stateful venue book for the shared contract suite and unknown-order
/// reconciliation tests. The legacy fake above keeps returning one fixed
/// position and order so the 57.1/72.1 tests stay as they were.
#[derive(Clone)]
struct BookPosition {
    id: i64,
    symbol_id: i64,
    side: i64,
    volume: i64,
    price: f64,
    stop: Option<f64>,
    take: Option<f64>,
    opened_ms: i64,
    client_order_id: Option<String>,
}

#[derive(Clone)]
struct BookOrder {
    id: i64,
    symbol_id: i64,
    side: i64,
    order_type: i64,
    volume: i64,
    price: Option<f64>,
    stop: Option<f64>,
    take: Option<f64>,
    status: i64,
    created_ms: i64,
    client_order_id: String,
}

#[derive(Clone)]
struct Book {
    /// `ProtoOATrader.accountType`: 0 = HEDGED, 1 = NETTED.
    account_type: i64,
    positions: Vec<BookPosition>,
    orders: Vec<BookOrder>,
    /// Every execution deal the venue remembers for `2133` (72.2 / 70.24).
    deals: Vec<Value>,
    /// `ProtoOATrader.balance`, in minor units at `moneyDigits = 2`.
    balance: i64,
    next_order: i64,
    next_position: i64,
    /// Signed like the venue: a charge is negative, a rebate positive.
    fill_commission: Arc<Mutex<i64>>,
}

impl Book {
    fn new(account_type: i64) -> Self {
        Self {
            account_type,
            positions: Vec::new(),
            orders: Vec::new(),
            deals: Vec::new(),
            balance: 100000,
            next_order: 7100,
            next_position: 9100,
            fill_commission: Arc::new(Mutex::new(-350)),
        }
    }

    fn snapshot(&self) -> Value {
        let positions: Vec<Value> = self
            .positions
            .iter()
            .map(|position| {
                let mut trade = json!({
                    "symbolId": position.symbol_id,
                    "volume": position.volume,
                    "tradeSide": position.side,
                    "openTimestamp": position.opened_ms
                });
                if let Some(key) = &position.client_order_id {
                    trade["clientOrderId"] = json!(key);
                }
                json!({
                    "positionId": position.id,
                    "tradeData": trade,
                    "positionStatus": 1,
                    "price": position.price,
                    "stopLoss": position.stop,
                    "takeProfit": position.take,
                    "usedMargin": 1250,
                    "moneyDigits": 2
                })
            })
            .collect();
        let orders: Vec<Value> = self
            .orders
            .iter()
            .map(|order| {
                let mut row = json!({
                    "orderId": order.id,
                    "tradeData": {
                        "symbolId": order.symbol_id,
                        "volume": order.volume,
                        "tradeSide": order.side,
                        "openTimestamp": order.created_ms
                    },
                    "orderType": order.order_type,
                    "orderStatus": order.status,
                    "clientOrderId": order.client_order_id
                });
                if let Some(price) = order.price {
                    // The venue uses the field for the order's own kind.
                    if order.order_type == 3 {
                        row["stopPrice"] = json!(price);
                    } else {
                        row["limitPrice"] = json!(price);
                    }
                }
                if let Some(stop) = order.stop {
                    row["stopLoss"] = json!(stop);
                }
                if let Some(take) = order.take {
                    row["takeProfit"] = json!(take);
                }
                row
            })
            .collect();
        json!({ "position": positions, "order": orders })
    }

    fn position_json(position: &BookPosition) -> Value {
        let mut trade = json!({
            "symbolId": position.symbol_id,
            "volume": position.volume,
            "tradeSide": position.side,
            "openTimestamp": position.opened_ms
        });
        if let Some(key) = &position.client_order_id {
            trade["clientOrderId"] = json!(key);
        }
        json!({
            "positionId": position.id,
            "tradeData": trade,
            "positionStatus": 1,
            "price": position.price,
            "stopLoss": position.stop,
            "takeProfit": position.take,
            "usedMargin": 1250,
            "moneyDigits": 2
        })
    }

    fn order_json(order: &BookOrder) -> Value {
        let mut row = json!({
            "orderId": order.id,
            "tradeData": {
                "symbolId": order.symbol_id,
                "volume": order.volume,
                "tradeSide": order.side,
                "openTimestamp": order.created_ms
            },
            "orderType": order.order_type,
            "orderStatus": order.status,
            "clientOrderId": order.client_order_id
        });
        if let Some(price) = order.price {
            if order.order_type == 3 {
                row["stopPrice"] = json!(price);
            } else {
                row["limitPrice"] = json!(price);
            }
        }
        if let Some(stop) = order.stop {
            row["stopLoss"] = json!(stop);
        }
        if let Some(take) = order.take {
            row["takeProfit"] = json!(take);
        }
        row
    }

    /// Apply a `2106` and return the `2126` event body the venue would send.
    fn place(&mut self, payload: &Value) -> Value {
        let symbol_id = payload["symbolId"].as_i64().unwrap_or(1);
        let side = payload["tradeSide"].as_i64().unwrap_or(1);
        let order_type = payload["orderType"].as_i64().unwrap_or(1);
        let volume = payload["volume"].as_i64().unwrap_or(0);
        let key = payload["clientOrderId"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let order_id = self.next_order;
        self.next_order += 1;
        let now_ms = now_ms();
        if order_type != 1 {
            let price = payload
                .get("limitPrice")
                .or_else(|| payload.get("stopPrice"))
                .and_then(Value::as_f64);
            self.orders.push(BookOrder {
                id: order_id,
                symbol_id,
                side,
                order_type,
                volume,
                price,
                stop: payload.get("stopLoss").and_then(Value::as_f64),
                take: payload.get("takeProfit").and_then(Value::as_f64),
                status: 1,
                created_ms: now_ms,
                client_order_id: key.clone(),
            });
            let order = self.orders.last().expect("just pushed");
            return json!({
                "ctidTraderAccountId": payload["ctidTraderAccountId"],
                "executionType": 2,
                "order": Self::order_json(order)
            });
        }
        let price = 1.1001;
        let position = if self.account_type == 0 {
            let id = self.next_position;
            self.next_position += 1;
            let position = BookPosition {
                id,
                symbol_id,
                side,
                volume,
                price,
                stop: None,
                take: None,
                opened_ms: now_ms,
                client_order_id: Some(key.clone()),
            };
            self.positions.push(position);
            self.positions.last().expect("just pushed").clone()
        } else if let Some(index) = self
            .positions
            .iter()
            .position(|row| row.symbol_id == symbol_id)
        {
            let existing_side = self.positions[index].side;
            if existing_side == side {
                let existing = &mut self.positions[index];
                let total = existing.volume + volume;
                existing.price = (existing.price * existing.volume as f64 + price * volume as f64)
                    / total as f64;
                existing.volume = total;
                existing.clone()
            } else if self.positions[index].volume > volume {
                let existing = &mut self.positions[index];
                existing.volume -= volume;
                existing.clone()
            } else if self.positions[index].volume == volume {
                self.positions.remove(index)
            } else {
                let remaining = volume - self.positions[index].volume;
                self.positions.remove(index);
                let id = self.next_position;
                self.next_position += 1;
                let position = BookPosition {
                    id,
                    symbol_id,
                    side,
                    volume: remaining,
                    price,
                    stop: None,
                    take: None,
                    opened_ms: now_ms,
                    client_order_id: Some(key.clone()),
                };
                self.positions.push(position);
                self.positions.last().expect("just pushed").clone()
            }
        } else {
            let id = self.next_position;
            self.next_position += 1;
            let position = BookPosition {
                id,
                symbol_id,
                side,
                volume,
                price,
                stop: None,
                take: None,
                opened_ms: now_ms,
                client_order_id: Some(key.clone()),
            };
            self.positions.push(position);
            self.positions.last().expect("just pushed").clone()
        };
        let order = BookOrder {
            id: order_id,
            symbol_id,
            side,
            order_type,
            volume,
            price: Some(price),
            stop: None,
            take: None,
            status: 2,
            created_ms: now_ms,
            client_order_id: key,
        };
        self.orders.push(order);
        let order = self.orders.last().expect("just pushed");
        let mut position_json = Self::position_json(&position);
        if position.volume == 0 {
            position_json = json!({});
        }
        let mut deal = json!({
            "dealId": order_id + 500,
            "orderId": order_id,
            "symbolId": symbol_id,
            "tradeSide": side,
            "volume": volume,
            "filledVolume": volume,
            "executionPrice": price,
            "positionId": position.id,
            "executionTimestamp": now_ms,
            "commission": *self.fill_commission.lock().expect("fill commission"),
            "moneyDigits": 2,
            "dealStatus": 2
        });
        if let Some(label) = payload.get("label").and_then(Value::as_str) {
            deal["label"] = json!(label);
        }
        self.deals.push(deal.clone());
        json!({
            "ctidTraderAccountId": payload["ctidTraderAccountId"],
            "executionType": 3,
            "order": Self::order_json(order),
            "position": position_json,
            "deal": deal
        })
    }
}

/// The fake venue: records every payload type in order and every access token
/// it is shown, and answers the four messages the handshake uses.
#[derive(Clone)]
struct Fake {
    frames: Arc<Mutex<Vec<u16>>>,
    tokens: Arc<Mutex<Vec<String>>>,
    /// The token the account list accepts first; anything else means the
    /// client has to refresh.
    accept: String,
    /// Answer `2173` with an error instead of a pair: the refresh token itself
    /// is dead and only the owner can fix it.
    refuse_refresh: bool,
    /// `2147` right after the spot subscription: the account session died
    /// under the live feed.
    invalidate_on_subscribe: Arc<Mutex<bool>>,
    /// Accept the subscription but send no spot events (a closed market).
    quiet_on_subscribe: Arc<Mutex<bool>>,
    /// Connections the fake currently holds open.
    active: Arc<AtomicUsize>,
    /// The last `2137` payload: the window and the count the client asked for.
    trendbars: Arc<Mutex<Option<Value>>>,
    /// Every `2127`/`2129` payload, in order: what the feed subscribed and
    /// unsubscribed (50.9).
    spots: Arc<Mutex<Vec<(u16, Value)>>>,
    /// Every trading payload (`2106`–`2111`), in order (57.1).
    orders: Arc<Mutex<Vec<(u16, Value)>>>,
    /// Answer `2106` with an order error instead of a fill.
    refuse: Arc<Mutex<bool>>,
    /// Push frames nobody asked for (a deposit, a stop-out) before the answer.
    noise: Arc<Mutex<bool>>,
    /// Answer `2106` with `ORDER_ACCEPTED` and then the fill, as the venue does.
    accepted: Arc<Mutex<bool>>,
    /// Take the order and drop the connection: its answer is lost.
    drop_order: Arc<Mutex<bool>>,
    /// In the stateful book, apply a dropped order to the venue before dropping
    /// the answer (the order is live but the trader never heard back).
    deliver_dropped: Arc<Mutex<bool>>,
    /// Drop the answer to an amend/cancel/close after taking the request.
    drop_modify: Arc<Mutex<bool>>,
    /// Answer reconcile (`2124`) with a platform error.
    fail_reconcile: Arc<Mutex<bool>>,
    drop_cancel: Arc<Mutex<bool>>,
    drop_close: Arc<Mutex<bool>>,
    /// Refuse `2110`, so a filled position keeps no stop and no take.
    refuse_protection: Arc<Mutex<bool>>,
    /// Close the socket after answering a market fill, so the protection
    /// amend cannot even be sent.
    close_after_fill: Arc<Mutex<bool>>,
    /// Answer `2133` (deal history) with a platform error.
    fail_deals: Arc<Mutex<bool>>,
    /// Claim more deal history exists than the page returned (truncated).
    deals_has_more: Arc<Mutex<bool>>,
    /// Answer `2133` with a malformed body (deal is not a list).
    malformed_deals: Arc<Mutex<bool>>,
    /// Every `2133` payload, in order: the window and page size asked for.
    deal_requests: Arc<Mutex<Vec<Value>>>,
    /// Reset the connection right after answering account auth (`2102`), so
    /// the following order frame fails on the write itself.
    reset_after_auth: Arc<Mutex<bool>>,
    /// Answer `2121` (trader balance) with a platform error.
    fail_trader: Arc<Mutex<bool>>,
    /// Fill a stranger's order first, and leave the key off our fill.
    stranger: Arc<Mutex<bool>>,
    /// The closing deal's `(commission, swap)`; `None` means the venue left
    /// the field out (70.17).
    close_costs: Arc<Mutex<(Option<i64>, Option<i64>)>>,
    /// The entry deal's commission, signed like the venue's balance delta
    /// (charge negative, rebate positive).
    fill_commission: Arc<Mutex<i64>>,
    /// Positions the fixed fixture's fills opened, so a later reconcile sees
    /// what the venue accepted even outside the stateful book.
    filled_positions: Arc<Mutex<Vec<Value>>>,
    /// The stateful book, used by the shared 36.1 suite and 72.2 unknown tests.
    stateful: bool,
    book: Arc<Mutex<Book>>,
}

impl Fake {
    fn new(accept: &str) -> Self {
        Self {
            frames: Arc::default(),
            tokens: Arc::default(),
            accept: accept.to_owned(),
            refuse_refresh: false,
            invalidate_on_subscribe: Arc::default(),
            quiet_on_subscribe: Arc::default(),
            active: Arc::default(),
            trendbars: Arc::default(),
            spots: Arc::default(),
            orders: Arc::default(),
            refuse: Arc::default(),
            noise: Arc::default(),
            accepted: Arc::default(),
            drop_order: Arc::default(),
            deliver_dropped: Arc::default(),
            drop_modify: Arc::default(),
            fail_reconcile: Arc::default(),
            drop_cancel: Arc::default(),
            drop_close: Arc::default(),
            refuse_protection: Arc::default(),
            close_after_fill: Arc::default(),
            fail_deals: Arc::default(),
            deals_has_more: Arc::default(),
            malformed_deals: Arc::default(),
            deal_requests: Arc::default(),
            reset_after_auth: Arc::default(),
            fail_trader: Arc::default(),
            stranger: Arc::default(),
            close_costs: Arc::new(Mutex::new((Some(-200), Some(0)))),
            fill_commission: Arc::new(Mutex::new(-350)),
            stateful: false,
            filled_positions: Arc::default(),
            // The legacy fake reports the venue default for the fixed fixture:
            // a netted account (ProtoOATrader.accountType = 1).
            book: Arc::new(Mutex::new(Book::new(1))),
        }
    }

    /// 31.4: the venue invalidates the account session mid-stream.
    fn invalidate_on_subscribe(&self) {
        *self.invalidate_on_subscribe.lock().expect("flag") = true;
    }

    fn quiet_on_subscribe(&self) {
        *self.quiet_on_subscribe.lock().expect("flag") = true;
    }

    fn active(&self) -> usize {
        self.active.load(Ordering::SeqCst)
    }

    fn refusing_refresh(accept: &str) -> Self {
        Self {
            refuse_refresh: true,
            ..Self::new(accept)
        }
    }

    fn frames(&self) -> Vec<u16> {
        self.frames.lock().expect("frames").clone()
    }

    fn spot_frames(&self) -> Vec<(u16, Value)> {
        self.spots.lock().expect("spots").clone()
    }

    /// Every recorded payload of one trading message, oldest first.
    fn order_bodies(&self, kind: u16) -> Vec<Value> {
        self.orders
            .lock()
            .expect("orders")
            .iter()
            .filter(|(sent, _)| *sent == kind)
            .map(|(_, body)| body.clone())
            .collect()
    }

    /// 57.1: the venue refuses the next order.
    fn refuse_orders(&self) {
        *self.refuse.lock().expect("refuse") = true;
    }

    /// 57.1: a deposit and a stop-out land on the account before the answer.
    fn with_noise(&self) {
        *self.noise.lock().expect("noise") = true;
    }

    /// 57.1: the order is accepted first and filled in a second frame.
    fn with_acceptance(&self) {
        *self.accepted.lock().expect("accepted") = true;
    }

    /// 57.1: the venue takes the order and dies before answering it.
    fn drop_next_order(&self) {
        *self.drop_order.lock().expect("drop") = true;
    }

    fn drop_next_modify(&self) {
        *self.drop_modify.lock().expect("drop") = true;
    }

    fn fail_reconcile(&self) {
        *self.fail_reconcile.lock().expect("reconcile") = true;
    }

    fn drop_next_cancel(&self) {
        *self.drop_cancel.lock().expect("drop") = true;
    }

    fn drop_next_close(&self) {
        *self.drop_close.lock().expect("drop") = true;
    }

    /// 72.2: a dropped order reaches the venue before the answer is lost.
    fn deliver_dropped(&self) {
        *self.deliver_dropped.lock().expect("deliver") = true;
    }

    /// 57.1: the venue refuses to set a stop and a take on the position.
    fn refuse_protection(&self) {
        *self.refuse_protection.lock().expect("protection") = true;
    }

    /// 70.24 (6) reviewer: the connection dies right after the fill answer.
    fn close_after_fill(&self) {
        *self.close_after_fill.lock().expect("close_after_fill") = true;
    }

    /// 70.24 (5): the venue's deal history cannot be read.
    fn fail_deals(&self) {
        *self.fail_deals.lock().expect("fail_deals") = true;
    }

    /// 70.24 (5 reviewer): the venue's deal page is truncated.
    fn truncate_deals(&self) {
        *self.deals_has_more.lock().expect("deals_has_more") = true;
    }

    /// 70.24 (5 reviewer): the venue's deal response is malformed.
    fn malformed_deals(&self) {
        *self.malformed_deals.lock().expect("malformed_deals") = true;
    }

    fn deal_requests(&self) -> Vec<Value> {
        self.deal_requests.lock().expect("deal_requests").clone()
    }

    fn reset_after_next_auth(&self) {
        *self.reset_after_auth.lock().expect("reset_after_auth") = true;
    }

    /// 70.24 (5 reviewer): the venue's trader balance cannot be read.
    fn fail_trader(&self) {
        *self.fail_trader.lock().expect("fail_trader") = true;
    }

    /// 57.1: another order of the same account fills first, without a key.
    fn with_stranger(&self) {
        *self.stranger.lock().expect("stranger") = true;
    }

    fn trendbar_request(&self) -> Value {
        self.trendbars
            .lock()
            .expect("request")
            .clone()
            .expect("no 2137 request")
    }

    fn tokens(&self) -> Vec<String> {
        self.tokens.lock().expect("tokens").clone()
    }

    async fn start(accept: &str) -> (Self, String) {
        Self::serve(Fake::new(accept)).await
    }

    async fn start_refusing_refresh(accept: &str) -> (Self, String) {
        Self::serve(Fake::refusing_refresh(accept)).await
    }

    async fn start_stateful(accept: &str, account_type: i64) -> (Self, String) {
        let mut fake = Fake::new(accept);
        fake.stateful = true;
        fake.book = Arc::new(Mutex::new(Book::new(account_type)));
        Self::serve(fake).await
    }

    async fn serve(fake: Self) -> (Self, String) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let address = listener.local_addr().expect("addr");
        let serving = fake.clone();
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                if *serving.close_after_fill.lock().expect("flag") {
                    // A hard reset after the fill answer makes the next write
                    // fail instead of lingering in the kernel buffer.
                    #[allow(deprecated)]
                    let _ = stream.set_linger(Some(Duration::ZERO));
                }
                let fake = serving.clone();
                tokio::spawn(async move {
                    fake.active.fetch_add(1, Ordering::SeqCst);
                    let Ok(socket) = tokio_tungstenite::accept_async(stream).await else {
                        fake.active.fetch_sub(1, Ordering::SeqCst);
                        return;
                    };
                    converse(socket, fake.clone()).await;
                    fake.active.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });
        (fake, format!("ws://{address}"))
    }
}

async fn converse(
    mut socket: tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>,
    fake: Fake,
) {
    while let Some(Ok(message)) = socket.next().await {
        let Message::Text(text) = message else {
            continue;
        };
        let Ok(message) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        let kind = message["payloadType"].as_u64().unwrap_or(0) as u16;
        fake.frames.lock().expect("frames").push(kind);
        let id = message["clientMsgId"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let payload = message.get("payload").cloned().unwrap_or(json!({}));
        let (reply_type, reply) = match kind {
            2100 => (2101, json!({})),
            51 => (51, json!({})),
            2149 => {
                let token = payload["accessToken"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                fake.tokens.lock().expect("tokens").push(token.clone());
                if token == fake.accept {
                    (
                        2150,
                        json!({
                            "ctidTraderAccount": [
                                {
                                    "ctidTraderAccountId": 4242,
                                    "isLive": false,
                                    "traderLogin": 1001,
                                    "brokerTitleShort": "Pepperstone"
                                },
                                {
                                    "ctidTraderAccountId": 4343,
                                    "isLive": true,
                                    "traderLogin": 1002,
                                    "brokerTitleShort": "Pepperstone"
                                }
                            ]
                        }),
                    )
                } else {
                    (
                        2142,
                        json!({
                            "errorCode": "CH_ACCESS_TOKEN_INVALID",
                            "description": "the access token expired"
                        }),
                    )
                }
            }
            2173 if fake.refuse_refresh => (
                2142,
                json!({
                    "errorCode": "CH_ACCESS_TOKEN_INVALID",
                    "description": "the refresh token is no longer valid"
                }),
            ),
            2173 => (
                2174,
                json!({
                    "accessToken": FRESH_ACCESS,
                    "refreshToken": FRESH_REFRESH,
                    "expiresIn": 2628000,
                    "tokenType": "bearer"
                }),
            ),
            2137 => {
                *fake.trendbars.lock().expect("request") = Some(payload.clone());
                (
                    2138,
                    json!({
                        "ctidTraderAccountId": 4242,
                        "period": 9,
                        "symbolId": 1,
                        "hasMore": false,
                        "trendbar": [
                            {
                                "volume": 42,
                                "low": 109875433,
                                "deltaOpen": 100,
                                "deltaClose": 200,
                                "deltaHigh": 300,
                                "utcTimestampInMinutes": 29000000
                            },
                            {
                                "volume": 7,
                                "low": 109900000,
                                "deltaOpen": 0,
                                "deltaClose": 500,
                                "deltaHigh": 900,
                                "utcTimestampInMinutes": 29000060
                            }
                        ]
                    }),
                )
            }
            2114 => (
                2115,
                json!({
                    "symbol": [
                        {
                            "symbolId": 1,
                            "symbolName": "EUR/USD",
                            "enabled": true,
                            "description": "Euro vs US Dollar"
                        },
                        {
                            "symbolId": 2,
                            "symbolName": "XAU/USD",
                            "enabled": true,
                            "description": "Gold vs US Dollar"
                        },
                        {
                            "symbolId": 3,
                            "symbolName": "OLD/USD",
                            "enabled": false
                        }
                    ]
                }),
            ),
            2116 => (
                2117,
                json!({
                    "symbol": [
                        { "symbolId": 1, "digits": 5, "pipPosition": 4, "lotSize": 10000000 },
                        { "symbolId": 2, "digits": 2, "pipPosition": 1, "lotSize": 100 }
                    ]
                }),
            ),
            2102 => (2103, json!({})),
            2121 if *fake.fail_trader.lock().expect("fail_trader") => (
                2142,
                json!({
                    "errorCode": "CH_SERVER_NOT_REACHABLE",
                    "description": "trader unavailable"
                }),
            ),
            2121 => (2122, {
                let book = fake.book.lock().expect("book");
                json!({
                    "trader": {
                        "balance": book.balance,
                        "moneyDigits": 2,
                        "depositAssetId": 1,
                        "accountType": book.account_type
                    }
                })
            }),
            2133 if *fake.fail_deals.lock().expect("fail_deals") => (
                2142,
                json!({
                    "errorCode": "CH_SERVER_NOT_REACHABLE",
                    "description": "deal history unavailable"
                }),
            ),
            2133 if *fake.malformed_deals.lock().expect("malformed_deals") => (
                2134,
                json!({
                    "ctidTraderAccountId": 4242,
                    "deal": "not-a-list",
                    "hasMore": false
                }),
            ),
            2133 => {
                fake.deal_requests
                    .lock()
                    .expect("deal_requests")
                    .push(payload.clone());
                let from = payload
                    .get("fromTimestamp")
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                let to = payload
                    .get("toTimestamp")
                    .and_then(Value::as_i64)
                    .unwrap_or(i64::MAX);
                let max = payload
                    .get("maxRows")
                    .and_then(Value::as_i64)
                    .filter(|rows| *rows > 0)
                    .unwrap_or(1000) as usize;
                let book = fake.book.lock().expect("book");
                let mut deals: Vec<Value> = book
                    .deals
                    .iter()
                    .filter(|deal| {
                        let ts = deal
                            .get("executionTimestamp")
                            .and_then(Value::as_i64)
                            .unwrap_or(0);
                        ts >= from && ts <= to
                    })
                    .cloned()
                    .collect();
                deals.sort_by_key(|deal| {
                    (
                        deal.get("executionTimestamp")
                            .and_then(Value::as_i64)
                            .unwrap_or(0),
                        deal.get("dealId").and_then(Value::as_i64).unwrap_or(0),
                    )
                });
                let truncated = *fake.deals_has_more.lock().expect("deals_has_more");
                let has_more = truncated || deals.len() > max;
                deals.truncate(max);
                (
                    2134,
                    json!({
                        "ctidTraderAccountId": 4242,
                        "deal": deals,
                        "hasMore": has_more
                    }),
                )
            }
            2112 => (2113, json!({ "asset": [{ "assetId": 1, "name": "USD" }] })),
            2124 if *fake.fail_reconcile.lock().expect("reconcile") => (
                2142,
                json!({
                    "errorCode": "CH_ACCESS_TOKEN_INVALID",
                    "description": "reconcile unavailable"
                }),
            ),
            2124 if fake.stateful => (2125, fake.book.lock().expect("book").snapshot()),
            2124 => {
                let mut body = json!({
                    "position": [{
                        "positionId": 9001,
                        "tradeData": {
                            "symbolId": 1,
                            "volume": 5000000,
                            "tradeSide": 1,
                            "openTimestamp": 1_700_000_000_000i64
                        },
                        "positionStatus": 1,
                        "price": 1.0955,
                        "stopLoss": 1.09,
                        "takeProfit": 1.10,
                        "usedMargin": 1250,
                        "moneyDigits": 2
                    }],
                    "order": [{
                        "orderId": 7001,
                        "tradeData": {
                            "symbolId": 1,
                            "volume": 1000000,
                            "tradeSide": 2,
                            "openTimestamp": 1_700_000_000_000i64
                        },
                        "orderType": 2,
                        "orderStatus": 1,
                        "limitPrice": 1.2,
                        "clientOrderId": "seed-1"
                    }]
                });
                if let Ok(filled) = fake.filled_positions.lock() {
                    if let Some(positions) = body["position"].as_array_mut() {
                        positions.extend(filled.iter().cloned());
                    }
                }
                (2125, body)
            }
            kind @ 2106..=2111 => {
                fake.orders
                    .lock()
                    .expect("orders")
                    .push((kind, payload.clone()));
                if kind == 2106 && std::mem::take(&mut *fake.drop_order.lock().expect("drop")) {
                    // The venue died holding the order: no answer at all.
                    if fake.stateful
                        && std::mem::take(&mut *fake.deliver_dropped.lock().expect("deliver"))
                    {
                        let _ = fake.book.lock().expect("book").place(&payload);
                    }
                    return;
                }
                if (kind == 2110 && std::mem::take(&mut *fake.drop_modify.lock().expect("drop")))
                    || (kind == 2108
                        && std::mem::take(&mut *fake.drop_cancel.lock().expect("drop")))
                    || (kind == 2111 && std::mem::take(&mut *fake.drop_close.lock().expect("drop")))
                {
                    return;
                }
                if kind == 2106 {
                    // 57.1: the venue pushes a deposit and a stop-out on the
                    // same account; neither is the answer to our order.
                    if *fake.noise.lock().expect("noise") {
                        for event in [
                            json!({
                                "ctidTraderAccountId": 4242,
                                "executionType": 10,
                                "depositWithdraw": { "operationType": 1, "balance": 0 }
                            }),
                            json!({
                                "ctidTraderAccountId": 4242,
                                "executionType": 3,
                                "isServerEvent": true,
                                "order": { "orderId": 5555, "tradeData": { "symbolId": 1, "volume": 5000000, "tradeSide": 1 }, "orderType": 1, "orderStatus": 2 },
                                "deal": { "dealId": 1, "orderId": 5555, "positionId": 9999, "executionPrice": 1.0 }
                            }),
                        ] {
                            let frame = json!({ "payloadType": 2126, "payload": event });
                            if socket
                                .send(Message::Text(frame.to_string().into()))
                                .await
                                .is_err()
                            {
                                return;
                            }
                        }
                    }
                    // And it accepts an order before the fill arrives.
                    if *fake.accepted.lock().expect("accepted") {
                        let frame = json!({
                            "payloadType": 2126,
                            "payload": {
                                "ctidTraderAccountId": payload["ctidTraderAccountId"],
                                "executionType": 2,
                                "order": {
                                    "orderId": 7100,
                                    "tradeData": { "symbolId": payload["symbolId"], "volume": payload["volume"], "tradeSide": payload["tradeSide"] },
                                    "orderType": payload["orderType"],
                                    "orderStatus": 1,
                                    "clientOrderId": payload["clientOrderId"]
                                }
                            }
                        });
                        if socket
                            .send(Message::Text(frame.to_string().into()))
                            .await
                            .is_err()
                        {
                            return;
                        }
                        if *fake.stranger.lock().expect("stranger") {
                            let frame = json!({
                                "payloadType": 2126,
                                "payload": {
                                    "ctidTraderAccountId": payload["ctidTraderAccountId"],
                                    "executionType": 3,
                                    "order": {
                                        "orderId": 7200,
                                        "tradeData": { "symbolId": payload["symbolId"], "volume": payload["volume"], "tradeSide": payload["tradeSide"] },
                                        "orderType": 1,
                                        "orderStatus": 2
                                    },
                                    "position": {
                                        "positionId": 9200,
                                        "tradeData": { "symbolId": payload["symbolId"], "volume": payload["volume"], "tradeSide": payload["tradeSide"] },
                                        "positionStatus": 1,
                                        "price": 1.2
                                    },
                                    "deal": {
                                        "executionPrice": 1.2,
                                        "filledVolume": payload["volume"],
                                        "executionTimestamp": 1_700_000_000_500i64,
                                        "commission": 0,
                                        "moneyDigits": 2
                                    }
                                }
                            });
                            if socket
                                .send(Message::Text(frame.to_string().into()))
                                .await
                                .is_err()
                            {
                                return;
                            }
                        }
                    }
                }
                let refused = *fake.refuse.lock().expect("refuse");
                let protection_refused =
                    kind == 2110 && *fake.refuse_protection.lock().expect("protection");
                let account = payload["ctidTraderAccountId"].clone();
                if fake.stateful {
                    let reply = if (kind == 2106 && refused) || protection_refused {
                        None
                    } else {
                        Some(match kind {
                            2106 => {
                                let mut book = fake.book.lock().expect("book");
                                book.place(&payload)
                            }
                            2109 => {
                                let mut book = fake.book.lock().expect("book");
                                let order_id = payload["orderId"].as_i64().unwrap_or(0);
                                let row = book.orders.iter_mut().find(|row| row.id == order_id);
                                if let Some(row) = row {
                                    // 70.26 (1): the venue removes a level left
                                    // out of an amend instead of keeping it.
                                    row.volume =
                                        payload.get("volume").and_then(Value::as_i64).unwrap_or(0);
                                    row.price = payload
                                        .get("limitPrice")
                                        .or_else(|| payload.get("stopPrice"))
                                        .and_then(Value::as_f64);
                                    row.stop = payload.get("stopLoss").and_then(Value::as_f64);
                                    row.take = payload.get("takeProfit").and_then(Value::as_f64);
                                    let order = Book::order_json(row);
                                    json!({
                                        "ctidTraderAccountId": account,
                                        "executionType": 4,
                                        "order": order
                                    })
                                } else {
                                    json!({ "ctidTraderAccountId": account })
                                }
                            }
                            2108 => {
                                let mut book = fake.book.lock().expect("book");
                                let order_id = payload["orderId"].as_i64().unwrap_or(0);
                                let row = book.orders.iter_mut().find(|row| row.id == order_id);
                                if let Some(row) = row {
                                    row.status = 5;
                                    let order = Book::order_json(row);
                                    json!({
                                        "ctidTraderAccountId": account,
                                        "executionType": 5,
                                        "order": order
                                    })
                                } else {
                                    json!({ "ctidTraderAccountId": account })
                                }
                            }
                            2110 => {
                                let mut book = fake.book.lock().expect("book");
                                let position_id = payload["positionId"].as_i64().unwrap_or(0);
                                let row =
                                    book.positions.iter_mut().find(|row| row.id == position_id);
                                if let Some(row) = row {
                                    // 70.26 (1): omitted stop/take removes the level.
                                    row.stop = payload.get("stopLoss").and_then(Value::as_f64);
                                    row.take = payload.get("takeProfit").and_then(Value::as_f64);
                                    let position = Book::position_json(row);
                                    json!({
                                        "ctidTraderAccountId": account,
                                        "executionType": 4,
                                        "position": position
                                    })
                                } else {
                                    json!({ "ctidTraderAccountId": account })
                                }
                            }
                            2111 => {
                                let mut book = fake.book.lock().expect("book");
                                let position_id = payload["positionId"].as_i64().unwrap_or(0);
                                let volume = payload["volume"].as_i64().unwrap_or(0);
                                let mut remaining = json!({});
                                if let Some(index) =
                                    book.positions.iter().position(|row| row.id == position_id)
                                {
                                    let closed = book.positions[index].volume.min(volume);
                                    if book.positions[index].volume > closed {
                                        book.positions[index].volume -= closed;
                                        remaining = Book::position_json(&book.positions[index]);
                                    } else {
                                        book.positions.remove(index);
                                    }
                                    let detail = json!({
                                        "entryPrice": 1.0955,
                                        "grossProfit": 290,
                                        "balance": 100000,
                                        "commission": -200,
                                        "swap": 0,
                                        "moneyDigits": 2
                                    });
                                    json!({
                                        "ctidTraderAccountId": account,
                                        "executionType": 3,
                                        "position": remaining,
                                        "deal": {
                                            "executionPrice": 1.11,
                                            "filledVolume": closed,
                                            "executionTimestamp": 1_700_000_002_000i64,
                                            "positionId": position_id,
                                            "closePositionDetail": detail
                                        }
                                    })
                                } else {
                                    json!({ "ctidTraderAccountId": account })
                                }
                            }
                            _ => json!({}),
                        })
                    };
                    match reply {
                        Some(reply) => (2126, reply),
                        None if protection_refused => (
                            2132,
                            json!({
                                "ctidTraderAccountId": account,
                                "errorCode": "INVALID_STOP_LOSS",
                                "description": "the stop loss is too close to the market price"
                            }),
                        ),
                        None => (
                            2132,
                            json!({
                                "ctidTraderAccountId": account,
                                "errorCode": "TRADING_DISABLED",
                                "description": "the market is closed"
                            }),
                        ),
                    }
                } else if kind == 2106 && refused {
                    (
                        2132,
                        json!({
                            "ctidTraderAccountId": account,
                            "errorCode": "TRADING_DISABLED",
                            "description": "the market is closed"
                        }),
                    )
                } else if protection_refused {
                    (
                        2132,
                        json!({
                            "ctidTraderAccountId": account,
                            "errorCode": "INVALID_STOP_LOSS",
                            "description": "the stop loss is too close to the market price"
                        }),
                    )
                } else {
                    let reply = match kind {
                        // A pending order rests: the acceptance is its answer.
                        2106 if payload["orderType"].as_i64() != Some(1) => json!({
                            "ctidTraderAccountId": account,
                            "executionType": 2,
                            "order": {
                                "orderId": 7100,
                                "tradeData": { "symbolId": payload["symbolId"], "volume": payload["volume"], "tradeSide": payload["tradeSide"] },
                                "orderType": payload["orderType"],
                                "orderStatus": 1,
                                "clientOrderId": payload["clientOrderId"]
                            }
                        }),
                        2106 => {
                            let mut order = json!({
                                "orderId": 7100,
                                "tradeData": { "symbolId": payload["symbolId"], "volume": payload["volume"], "tradeSide": payload["tradeSide"] },
                                "orderType": payload["orderType"],
                                "orderStatus": 2
                            });
                            if !*fake.stranger.lock().expect("stranger") {
                                order["clientOrderId"] = payload["clientOrderId"].clone();
                            }
                            json!({
                                "ctidTraderAccountId": account,
                                "executionType": 3,
                                "order": order,
                            "position": {
                                "positionId": 9100,
                                "tradeData": { "symbolId": payload["symbolId"], "volume": payload["volume"], "tradeSide": payload["tradeSide"] },
                                "positionStatus": 1,
                                "price": 1.1001
                            },
                            "deal": {
                                "executionPrice": 1.1001,
                                "filledVolume": payload["volume"],
                                "executionTimestamp": 1_700_000_001_000i64,
                                "commission": *fake.fill_commission.lock().expect("fill commission"),
                                "moneyDigits": 2
                            }
                            })
                        }
                        2108 => json!({
                            "ctidTraderAccountId": account,
                            "executionType": 5,
                            "order": {
                                "orderId": payload["orderId"],
                                "tradeData": { "symbolId": 1, "volume": 1000000, "tradeSide": 2 },
                                "orderType": 2,
                                "orderStatus": 5
                            }
                        }),
                        2109 => json!({
                            "ctidTraderAccountId": account,
                            "executionType": 4,
                            "order": {
                                "orderId": payload["orderId"],
                                "tradeData": {
                                    "symbolId": 1,
                                    "volume": payload.get("volume").cloned().unwrap_or(Value::Null),
                                    "tradeSide": 2
                                },
                                "orderType": 2,
                                "orderStatus": 1,
                                "limitPrice": payload.get("limitPrice").cloned().unwrap_or(Value::Null),
                                "stopLoss": payload.get("stopLoss").cloned().unwrap_or(Value::Null),
                                "takeProfit": payload.get("takeProfit").cloned().unwrap_or(Value::Null)
                            }
                        }),
                        2110 => json!({
                            "ctidTraderAccountId": account,
                            "executionType": 4,
                            "position": {
                                "positionId": payload["positionId"],
                                "tradeData": { "symbolId": 1, "volume": 5000000, "tradeSide": 1 },
                                "positionStatus": 1,
                                "stopLoss": payload.get("stopLoss").cloned().unwrap_or(Value::Null),
                                "takeProfit": payload.get("takeProfit").cloned().unwrap_or(Value::Null)
                            }
                        }),
                        _ => {
                            let (commission, swap) = *fake.close_costs.lock().expect("close costs");
                            let mut detail = json!({
                                "entryPrice": 1.0955,
                                "grossProfit": 290,
                                "balance": 100000,
                                "moneyDigits": 2
                            });
                            if let Some(commission) = commission {
                                detail["commission"] = json!(commission);
                            }
                            if let Some(swap) = swap {
                                detail["swap"] = json!(swap);
                            }
                            json!({
                                "ctidTraderAccountId": account,
                                "executionType": 3,
                                "position": {
                                    "positionId": payload["positionId"],
                                    "tradeData": { "symbolId": 1, "volume": 5000000, "tradeSide": 1 },
                                    "positionStatus": 1,
                                    "price": 1.11
                                },
                                "deal": {
                                    "executionPrice": 1.11,
                                    "filledVolume": payload["volume"],
                                    "executionTimestamp": 1_700_000_002_000i64,
                                    "closePositionDetail": detail
                                }
                            })
                        }
                    };
                    if kind == 2106 {
                        if let Some(position) = reply.get("position") {
                            let nonempty = position
                                .as_object()
                                .is_some_and(|object| !object.is_empty());
                            if nonempty {
                                fake.filled_positions
                                    .lock()
                                    .expect("filled positions")
                                    .push(position.clone());
                            }
                        }
                    }
                    (2126, reply)
                }
            }
            2127 => {
                fake.spots
                    .lock()
                    .expect("spots")
                    .push((2127, payload.clone()));
                (2128, json!({ "subscribedSymbolId": payload["symbolId"] }))
            }
            2129 => {
                fake.spots
                    .lock()
                    .expect("spots")
                    .push((2129, payload.clone()));
                (2130, json!({}))
            }
            _ => (0, json!({})),
        };
        if reply_type == 0 {
            continue;
        }
        let frame = json!({
            "clientMsgId": id,
            "payloadType": reply_type,
            "payload": reply,
        });
        if socket
            .send(Message::Text(frame.to_string().into()))
            .await
            .is_err()
        {
            return;
        }
        if kind == 2106 && std::mem::take(&mut *fake.close_after_fill.lock().expect("flag")) {
            let _ = socket.send(Message::Close(None)).await;
            return;
        }
        if kind == 2102 && std::mem::take(&mut *fake.reset_after_auth.lock().expect("flag")) {
            // A hard reset with no close frame: the client's next write fails
            // on the socket itself, not while waiting for an answer.
            #[allow(deprecated)]
            let _ = socket.get_mut().set_linger(Some(Duration::ZERO));
            return;
        }
        if kind != 2127 {
            continue;
        }
        // 31.4: the live feed. A bid-only delta, then an ask that completes
        // the quote, then a trendbar-only event that is not a quote.
        let mut events = vec![
            json!({ "symbolId": 1, "bid": 109875, "timestamp": 1_700_000_000_000_i64 }),
            json!({ "symbolId": 1, "ask": 109900, "timestamp": 1_700_000_001_000_i64 }),
        ];
        if *fake.invalidate_on_subscribe.lock().expect("flag") {
            events = vec![];
            let frame = json!({
                "payloadType": 2147,
                "payload": { "ctidTraderAccountId": 4242 }
            });
            if socket
                .send(Message::Text(frame.to_string().into()))
                .await
                .is_err()
            {
                return;
            }
        }
        if *fake.quiet_on_subscribe.lock().expect("flag") {
            events = vec![];
        }
        for payload in events {
            let frame = json!({ "payloadType": 2131, "payload": payload });
            if socket
                .send(Message::Text(frame.to_string().into()))
                .await
                .is_err()
            {
                return;
            }
        }
    }
}

fn credential(access: &str) -> Value {
    json!({
        "client_id": "app-1",
        "client_secret": CLIENT_SECRET,
        "access_token": access,
        "refresh_token": REFRESH,
        "environment": "demo"
    })
}

async fn create(state: &AppState, token: &str, credential: Value) -> (StatusCode, Value) {
    let response = call(
        state,
        request(
            Method::POST,
            "/api/accounts",
            Some(json!({
                "label": "Pepperstone demo",
                "platform": "ctrader",
                "mode": "demo",
                "credential": credential
            })),
            Some(token),
        ),
    )
    .await;
    let status = response.status();
    let body = text(response).await;
    (
        status,
        serde_json::from_str(&body).unwrap_or(Value::String(body)),
    )
}

#[tokio::test]
async fn a_ctrader_account_tests_and_lists_the_fake_accounts() {
    let (fake, url) = Fake::start(ACCESS).await;
    let (state, _store) = state().await;
    state.set_ctrader_url(&url);
    let token = login(&state).await;

    let (status, created) = create(&state, &token, credential(ACCESS)).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let id = created["id"].as_str().expect("id").to_owned();
    // The wire shape says nothing about the value, only that it exists.
    assert_eq!(created["hasSecret"], json!(true));
    assert!(created.get("credential").is_none(), "{created}");

    let response = call(
        &state,
        request(
            Method::POST,
            &format!("/api/accounts/{id}/test"),
            None,
            Some(&token),
        ),
    )
    .await;
    let body = text(response).await;
    let result: Value = serde_json::from_str(&body).expect("test result");
    assert_eq!(result["ok"], json!(true), "{body}");
    let accounts = result["accounts"].as_array().expect("accounts");
    assert_eq!(accounts.len(), 2, "{body}");
    assert_eq!(accounts[0]["traderLogin"], json!(1001));
    assert_eq!(accounts[0]["isLive"], json!(false));
    assert_eq!(accounts[0]["brokerTitleShort"], json!("Pepperstone"));
    assert_eq!(accounts[1]["isLive"], json!(true));

    // The account list was asked before the account auth, and the token was
    // accepted as stored (no refresh on the happy path).
    assert_eq!(fake.frames(), [2100, 2149, 2102]);
    assert_eq!(fake.tokens(), [ACCESS]);

    // The card metadata is filled from the secret, and the pick persisted.
    let response = call(
        &state,
        request(
            Method::GET,
            &format!("/api/accounts/{id}"),
            None,
            Some(&token),
        ),
    )
    .await;
    let body = text(response).await;
    let account: Value = serde_json::from_str(&body).expect("account");
    assert_eq!(account["connected"], json!(true), "{body}");
    assert_eq!(account["environment"], json!("demo"));
    assert_eq!(account["login"], json!("1001"));
    assert!(account["expiresAt"].is_null(), "{body}");
    assert!(account["lastOk"].as_i64().is_some(), "{body}");
    assert!(!body.contains(ACCESS), "{body}");

    // The picker of 50.2 writes `login` alone; the pair is untouched.
    let response = call(
        &state,
        request(
            Method::PATCH,
            &format!("/api/accounts/{id}"),
            Some(json!({ "login": "1002" })),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = text(response).await;
    let account: Value = serde_json::from_str(&body).expect("account");
    assert_eq!(account["login"], json!("1002"), "{body}");
    assert!(!body.contains(ACCESS), "{body}");
}

#[tokio::test]
async fn a_refreshed_pair_is_persisted_and_used_on_the_next_start() {
    // The stored token is already dead; the fake only accepts the fresh one.
    let (fake, url) = Fake::start(FRESH_ACCESS).await;
    let (state, store) = state().await;
    state.set_ctrader_url(&url);
    let token = login(&state).await;
    let (status, created) = create(&state, &token, credential(ACCESS)).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let id = created["id"].as_str().expect("id").to_owned();

    let response = call(
        &state,
        request(
            Method::POST,
            &format!("/api/accounts/{id}/test"),
            None,
            Some(&token),
        ),
    )
    .await;
    let body = text(response).await;
    let result: Value = serde_json::from_str(&body).expect("test result");
    assert_eq!(result["ok"], json!(true), "{body}");
    // App auth → refused list → refresh → list → account auth.
    assert_eq!(fake.frames(), [2100, 2149, 2173, 2149, 2102]);
    assert_eq!(fake.tokens(), [ACCESS, FRESH_ACCESS]);

    // The new pair is in the encrypted store, with the expiry from `expiresIn`.
    let (secret_id, user_id): (Option<String>, Option<i64>) =
        sqlx::query_as("SELECT secret_id, user_id FROM accounts WHERE id = ?")
            .bind(&id)
            .fetch_one(&state.pool)
            .await
            .expect("row");
    let stored = store
        .get(user_id, &secret_id.expect("secret"))
        .await
        .expect("get")
        .expect("stored");
    assert!(stored.contains(FRESH_ACCESS), "{stored}");
    assert!(stored.contains(FRESH_REFRESH), "{stored}");
    assert!(!stored.contains(ACCESS), "{stored}");
    assert!(stored.contains("expires_at"), "{stored}");

    // The next start uses the stored pair: no second refresh.
    let response = call(
        &state,
        request(
            Method::POST,
            &format!("/api/accounts/{id}/test"),
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = text(response).await;
    assert_eq!(
        serde_json::from_str::<Value>(&body).expect("result")["ok"],
        json!(true),
        "{body}"
    );
    assert_eq!(
        fake.frames(),
        [2100, 2149, 2173, 2149, 2102, 2100, 2149, 2102],
        "the second run starts with the stored pair and refreshes nothing"
    );
    assert_eq!(fake.tokens(), [ACCESS, FRESH_ACCESS, FRESH_ACCESS]);
}

#[tokio::test]
async fn no_response_log_or_audit_line_contains_a_secret_or_a_token() {
    let logs = Logs::default();
    let _ = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(logs.clone())
        .with_max_level(tracing::Level::DEBUG)
        .try_init();

    let (_fake, url) = Fake::start(FRESH_ACCESS).await;
    let (state, _store) = state().await;
    state.set_ctrader_url(&url);
    let token = login(&state).await;
    let (_, created) = create(&state, &token, credential(ACCESS)).await;
    let id = created["id"].as_str().expect("id").to_owned();

    let mut bodies = vec![created.to_string()];
    for (method, uri, body) in [
        (Method::GET, "/api/accounts".to_owned(), None),
        (Method::GET, format!("/api/accounts/{id}"), None),
        (Method::POST, format!("/api/accounts/{id}/test"), None),
        (
            Method::PATCH,
            format!("/api/accounts/{id}"),
            Some(json!({ "label": "Renamed" })),
        ),
    ] {
        bodies.push(text(call(&state, request(method, &uri, body, Some(&token))).await).await);
    }
    // A second test runs the refresh inside the saved pair.
    bodies.push(
        text(
            call(
                &state,
                request(
                    Method::POST,
                    &format!("/api/accounts/{id}/test"),
                    None,
                    Some(&token),
                ),
            )
            .await,
        )
        .await,
    );

    let audit: Vec<(String, String)> = sqlx::query_as("SELECT action, detail_json FROM audit")
        .fetch_all(&state.pool)
        .await
        .expect("audit");
    let audit_text: String = audit
        .into_iter()
        .map(|(action, detail)| format!("{action} {detail}"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(audit_text.contains("account.create"), "{audit_text}");

    for (what, haystack) in [
        ("a response", bodies.join("\n")),
        ("the log", logs.text()),
        ("an audit row", audit_text),
    ] {
        for secret in [ACCESS, REFRESH, CLIENT_SECRET, FRESH_ACCESS, FRESH_REFRESH] {
            assert!(
                !haystack.contains(secret),
                "{what} carries the credential: {haystack}"
            );
        }
    }
}

#[tokio::test]
async fn the_environment_seeds_only_without_a_ctrader_row() {
    let (state, _store) = state().await;
    let env = |key: &str| match key {
        "OCD_CTRADER_CLIENT_ID" => Some("app-1".to_owned()),
        "OCD_CTRADER_SECRET" => Some(CLIENT_SECRET.to_owned()),
        "OCD_CTRADER_ACCESS_TOKEN" => Some(ACCESS.to_owned()),
        "OCD_CTRADER_ENV" => Some("demo".to_owned()),
        _ => None,
    };

    // No row: the environment is the seed the 31.x feed would use.
    let seeded = accounts::ctrader_credentials(&state, env).await;
    assert_eq!(seeded.len(), 1);
    assert_eq!(seeded[0].tokens.access_token, ACCESS);

    // One enabled row: the environment is ignored.
    let token = login(&state).await;
    let (status, _) = create(&state, &token, credential("row-access")).await;
    assert_eq!(status, StatusCode::OK);
    let stored = accounts::ctrader_credentials(&state, env).await;
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].tokens.access_token, "row-access");

    // No account left: the seed returns.
    sqlx::query("DELETE FROM accounts")
        .execute(&state.pool)
        .await
        .expect("delete");
    let fallback = accounts::ctrader_credentials(&state, env).await;
    assert_eq!(fallback.len(), 1);
    assert_eq!(fallback[0].tokens.access_token, ACCESS);
}

// ── 31.2: the client itself, a source row and the captured fixtures ──────

async fn create_source(state: &AppState, token: &str, mut fields: Value) -> (StatusCode, Value) {
    // The registry keeps the environment in the row, not among the fields.
    fields
        .as_object_mut()
        .expect("object")
        .remove("environment");
    let response = call(
        state,
        request(
            Method::POST,
            "/api/sources",
            Some(json!({
                "kind": "ctrader",
                "label": "Pepperstone demo",
                "environment": "demo",
                "fields": fields
            })),
            Some(token),
        ),
    )
    .await;
    let status = response.status();
    let body = text(response).await;
    (
        status,
        serde_json::from_str(&body).unwrap_or(Value::String(body)),
    )
}

#[tokio::test]
async fn the_connection_heartbeats_and_the_source_test_lists_the_accounts() {
    // The stored access token is stale: the source test has to refresh, store
    // the fresh pair in the source's secret, and list the accounts.
    let (fake, url) = Fake::start(FRESH_ACCESS).await;
    let (state, store) = state().await;
    state.set_ctrader_url(&url);
    let token = login(&state).await;
    let (status, created) = create_source(&state, &token, credential(ACCESS)).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let id = created["id"].as_str().expect("id").to_owned();
    assert_eq!(created["hasSecret"], json!(true));
    assert!(!created.to_string().contains(CLIENT_SECRET), "{created}");

    let response = call(
        &state,
        request(
            Method::POST,
            &format!("/api/sources/{id}/test"),
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = text(response).await;
    let result: Value = serde_json::from_str(&body).expect("probe");
    assert_eq!(result["ok"], json!(true), "{body}");
    assert!(
        result["detail"]
            .as_str()
            .unwrap_or_default()
            .contains("2 accounts"),
        "{body}"
    );
    assert_eq!(fake.frames(), [2100, 2149, 2173, 2149, 2102]);

    // The fresh pair lives in the row's encrypted secret, with the fields the
    // form wrote untouched.
    let (secret_id, user_id): (Option<String>, Option<i64>) =
        sqlx::query_as("SELECT secret_id, user_id FROM sources WHERE id = ?")
            .bind(&id)
            .fetch_one(&state.pool)
            .await
            .expect("row");
    let stored = store
        .get(user_id, &secret_id.clone().expect("secret"))
        .await
        .expect("get")
        .expect("stored");
    assert!(stored.contains(FRESH_ACCESS), "{stored}");
    assert!(stored.contains(FRESH_REFRESH), "{stored}");
    assert!(!stored.contains(ACCESS), "{stored}");
    assert!(stored.contains("app-1"), "{stored}");

    // A second test keeps the pair it stored: no refresh again.
    let response = call(
        &state,
        request(
            Method::POST,
            &format!("/api/sources/{id}/test"),
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = text(response).await;
    assert_eq!(
        serde_json::from_str::<Value>(&body).expect("probe")["ok"],
        json!(true),
        "{body}"
    );
    assert_eq!(
        fake.frames(),
        [2100, 2149, 2173, 2149, 2102, 2100, 2149, 2102],
        "the second test reuses the stored pair"
    );
}

#[tokio::test]
async fn a_dead_refresh_token_marks_the_source_reauthorize_and_stops() {
    let (fake, url) = Fake::start_refusing_refresh(ACCESS).await;
    let (state, _store) = state().await;
    state.set_ctrader_url(&url);
    let token = login(&state).await;
    // The stored token is stale, so the list is refused and the refresh runs.
    let (status, created) = create_source(&state, &token, credential("tok-STALE")).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let id = created["id"].as_str().expect("id").to_owned();

    let response = call(
        &state,
        request(
            Method::POST,
            &format!("/api/sources/{id}/test"),
            None,
            Some(&token),
        ),
    )
    .await;
    let body = text(response).await;
    let result: Value = serde_json::from_str(&body).expect("probe");
    assert_eq!(result["ok"], json!(false), "{body}");
    assert!(
        result["error"]
            .as_str()
            .unwrap_or_default()
            .contains("re-authorize"),
        "{body}"
    );

    // One attempt, no retry storm, and the row says what to do.
    assert_eq!(fake.frames(), [2100, 2149, 2173]);
    let (status,): (String,) = sqlx::query_as("SELECT status FROM sources WHERE id = ?")
        .bind(&id)
        .fetch_one(&state.pool)
        .await
        .expect("row");
    assert_eq!(status, "ctrader token expired, re-authorize");
}

#[tokio::test]
async fn the_client_sends_a_heartbeat_on_the_wire() {
    let (fake, url) = Fake::start(ACCESS).await;
    let fields = credential(ACCESS);
    let credentials = ocd::ctrader::Credentials::from_fields(fields.as_object().expect("object"))
        .expect("parses");
    let mut session = ocd::ctrader::authorize(&url, &credentials, None, &ocd::net::Route::direct())
        .await
        .expect("handshake");
    assert_eq!(session.account.trader_login, 1001);
    session.heartbeat().await.expect("heartbeat");
    session.heartbeat().await.expect("heartbeat");
    // The fake answers on its own task: give it a moment to record the frames.
    for _ in 0..50 {
        if fake.frames().len() == 5 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(fake.frames(), [2100, 2149, 2102, 51, 51]);
}

#[test]
fn the_captured_fixtures_parse() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ctrader");
    let read = |name: &str| -> String {
        std::fs::read_to_string(dir.join(name))
            .unwrap_or_else(|error| panic!("fixtures/ctrader/{name}: {error}"))
    };

    // The token-bearing messages are never kept: no fixture may carry one.
    for name in [
        "app-auth-res.json",
        "account-list-res.json",
        "account-auth-res.json",
        "error-res.json",
    ] {
        let text = read(name);
        for key in ["accessToken", "refreshToken", "clientSecret"] {
            assert!(!text.contains(key), "fixtures/ctrader/{name} carries {key}");
        }
    }

    let app: Value = serde_json::from_str(&read("app-auth-res.json")).expect("app auth");
    assert!(app.is_object(), "{app}");

    let list: Value = serde_json::from_str(&read("account-list-res.json")).expect("account list");
    let accounts: Vec<ocd::ctrader::TraderAccount> =
        serde_json::from_value(list["ctidTraderAccount"].clone()).expect("accounts");
    assert!(!accounts.is_empty(), "{list}");
    assert!(accounts
        .iter()
        .all(|account| account.ctid_trader_account_id > 0));
    // The feed reads a demo account, so at least one must be demo.
    assert!(
        accounts.iter().any(|account| !account.is_live),
        "{accounts:?}"
    );
    assert!(accounts
        .iter()
        .all(|account| !account.broker_title_short.is_empty()));

    let auth: Value = serde_json::from_str(&read("account-auth-res.json")).expect("account auth");
    assert!(auth.is_object(), "{auth}");

    let error: Value = serde_json::from_str(&read("error-res.json")).expect("error");
    let code = error["errorCode"].as_str().expect("errorCode");
    assert_eq!(code, "CH_ACCESS_TOKEN_INVALID", "{error}");
    assert!(!error["description"].as_str().unwrap_or_default().is_empty());
}

// ── 31.3: symbols and candles ────────────────────────────────────────────

async fn session(url: &str) -> ocd::ctrader::Session {
    let fields = credential(ACCESS);
    let credentials = ocd::ctrader::Credentials::from_fields(fields.as_object().expect("object"))
        .expect("parses");
    ocd::ctrader::authorize(url, &credentials, None, &ocd::net::Route::direct())
        .await
        .expect("handshake")
}

#[tokio::test]
async fn symbols_and_candles_come_from_the_fake_venue() {
    let (fake, url) = Fake::start(ACCESS).await;
    let mut session = session(&url).await;

    let symbols = session.load_symbols().await.expect("symbols");
    let names: Vec<&str> = symbols.iter().map(|symbol| symbol.name.as_str()).collect();
    assert_eq!(names, ["EUR/USD", "XAU/USD"], "the disabled one is dropped");
    let eurusd = session.symbol("EURUSD").expect("EURUSD");
    assert_eq!(eurusd.digits, 5);
    assert_eq!(eurusd.symbol_id, 1);
    assert_eq!(
        session
            .symbol("eurusd")
            .expect("case-insensitive")
            .symbol_id,
        1
    );

    // One page, trimmed to [from, to) and scaled from the low.
    let candles = session
        .trendbars(eurusd.symbol_id, eurusd.digits, "H1", 0, i64::MAX / 2, 100)
        .await
        .expect("trendbars");
    assert_eq!(candles.len(), 2, "{candles:?}");
    assert_eq!(candles[0].time, 29000000 * 60);
    assert_eq!(candles[0].low, 1098.75433);
    assert_eq!(candles[0].open, 1098.75533);
    assert_eq!(candles[0].close, 1098.75633);
    assert_eq!(candles[0].high, 1098.75733);
    assert_eq!(candles[0].volume, 42);
    assert_eq!(candles[1].close, 1099.005);
    assert_eq!(fake.frames(), [2100, 2149, 2102, 2114, 2116, 2137]);

    // An unknown timeframe is refused before any request leaves.
    assert!(ocd::ctrader::period("3h").is_none());
    assert!(ocd::ctrader::period("1h").is_some());
    // A `limit`-only request asks for that many bars: 100 H1 is 100 hours,
    // not the 24 that used to give 23 bars (31.5).
    assert_eq!(ocd::ctrader::timeframe_minutes("1h"), Some(60));
    assert_eq!(ocd::ctrader::timeframe_minutes("1m"), Some(1));
    assert_eq!(ocd::ctrader::timeframe_minutes("1d"), Some(1440));
    assert_eq!(ocd::ctrader::timeframe_minutes("3h"), None);
}

#[test]
fn the_captured_symbols_and_trendbars_scale_into_candles() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ctrader");
    let read = |name: &str| -> String {
        std::fs::read_to_string(dir.join(name))
            .unwrap_or_else(|error| panic!("fixtures/ctrader/{name}: {error}"))
    };
    let light: Value = serde_json::from_str(&read("symbols-res.json")).expect("2115");
    let full: Value = serde_json::from_str(&read("symbols-by-id-res.json")).expect("2117");
    let symbols = ocd::ctrader::parse_symbols(&light, &full);
    assert!(!symbols.is_empty(), "no symbol in the fixture");
    let eurusd = symbols
        .iter()
        .find(|symbol| symbol.native() == "EURUSD")
        .expect("EURUSD in the demo symbol list");
    assert_eq!(eurusd.digits, 5, "{eurusd:?}");

    // The terminal's shape: `ctrader:EURUSD`, tick size from digits.
    let mapped = ocd::ctrader::symbols_of(&symbols);
    let eurusd_symbol = mapped
        .iter()
        .find(|symbol| symbol.id == "ctrader:EURUSD")
        .expect("EURUSD in the list");
    assert_eq!(eurusd_symbol.name, "EURUSD");
    assert_eq!(eurusd_symbol.tick_size, 0.00001);
    assert_eq!(eurusd_symbol.source, "ctrader");
    assert_eq!(eurusd_symbol.market, "fx");
    assert_eq!(eurusd_symbol.category, "FOREX");
    assert_eq!(eurusd_symbol.contract_size, 100_000.0);
    let gold = mapped
        .iter()
        .find(|symbol| symbol.id == "ctrader:XAUUSD")
        .expect("XAUUSD in the list");
    assert_eq!(gold.category, "METALS", "{gold:?}");
    assert_eq!(gold.tick_size, 0.01);
    let index = mapped
        .iter()
        .find(|symbol| symbol.id == "ctrader:US500")
        .expect("US500 in the list");
    assert_eq!(index.category, "INDICES", "{index:?}");
    assert_eq!(index.tick_size, 0.1);
    assert_eq!(ocd::ctrader::tick_size(2), 0.01);
    assert_eq!(ocd::ctrader::tick_size(5), 0.00001);
    let venue = ocd::source::VenueSymbol::parse("ctrader:EURUSD").expect("grammar");
    assert_eq!(venue.source, ocd::source::SourceId::Ctrader);
    assert_eq!(venue.symbol, "EURUSD");
    assert_eq!(venue.format(), "ctrader:EURUSD");

    let bars: Value = serde_json::from_str(&read("trendbars-res.json")).expect("2138");
    let list: Vec<ocd::ctrader::Trendbar> =
        serde_json::from_value(bars["trendbar"].clone()).expect("trendbar");
    assert!(!list.is_empty(), "no trendbar in the fixture");
    for bar in &list {
        let candle = bar.to_candle(eurusd.digits);
        assert!(candle.low > 0.0, "{candle:?}");
        assert!(candle.open >= candle.low, "{candle:?}");
        assert!(candle.high >= candle.open, "{candle:?}");
        assert!(candle.close >= candle.low, "{candle:?}");
        assert!(candle.high >= candle.open.max(candle.close), "{candle:?}");
        // Rounded to the symbol's digits, so 31.5 can compare with OANDA.
        let scaled = candle.close * 10_f64.powi(eurusd.digits as i32);
        assert!((scaled - scaled.round()).abs() < 1e-6, "{candle:?}");
        assert_eq!(candle.time % 60, 0);
        assert!(candle.volume > 0, "{candle:?}");
    }
}

// ── 31.4: live spots ─────────────────────────────────────────────────────

#[test]
fn spot_deltas_merge_into_a_quote_only_when_both_sides_are_known() {
    let mut merger = ocd::ctrader::SpotMerger::default();
    // One side alone cannot make a tick yet.
    assert_eq!(
        merger.merge(&json!({
            "symbolId": 1,
            "bid": 109875,
            "timestamp": 1_700_000_000_000_i64
        })),
        None
    );
    assert_eq!(
        merger.merge(&json!({
            "symbolId": 1,
            "ask": 109900,
            "timestamp": 1_700_000_001_000_i64
        })),
        Some((1, 1.09875, 1.099, 1_700_000_001))
    );
    // A later bid-only delta keeps the last ask, and its own timestamp is not
    // in the event: the previous one stands.
    assert_eq!(
        merger.merge(&json!({ "symbolId": 1, "bid": 109880 })),
        Some((1, 1.0988, 1.099, 1_700_000_001))
    );
    // A trendbar-only event is not a quote, and an unknown symbol has none.
    assert_eq!(
        merger.merge(&json!({ "symbolId": 1, "trendbar": [{ "volume": 2 }] })),
        Some((1, 1.0988, 1.099, 1_700_000_001))
    );
    assert_eq!(merger.merge(&json!({ "symbolId": 9, "bid": 1 })), None);
}

/// Poll a condition for up to five seconds, then report it: the feed tasks are
/// spawned, so a frame appears "soon", never synchronously.
async fn until(mut check: impl FnMut() -> bool) -> bool {
    for _ in 0..200 {
        if check() {
            return true;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    check()
}

async fn ctrader_source(url: &str) -> ocd::ctrader::CtraderSource {
    let fields = credential(ACCESS);
    let credentials = ocd::ctrader::Credentials::from_fields(fields.as_object().expect("object"))
        .expect("parses");
    ocd::ctrader::CtraderSource::new(credentials, url)
}

#[tokio::test]
async fn the_live_spot_stream_answers_ticks_with_the_terminal_id() {
    use ocd::{pricing::PriceSource, source::MarketSource};

    let (fake, url) = Fake::start(ACCESS).await;
    let source = ctrader_source(&url).await;
    let mut feed = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        source.stream(vec!["EURUSD".to_owned()]),
    )
    .await
    .expect("connect")
    .expect("stream");
    assert!(
        fake.frames().contains(&2127),
        "no spot subscription: {:?}",
        fake.frames()
    );

    let line = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let line = feed.recv().await.expect("a line").expect("no error");
            if source.parse(&line).is_some() {
                return line;
            }
        }
    })
    .await
    .expect("a tick");
    let tick = source.parse(&line).expect("a tick");
    assert_eq!(tick.instrument, "ctrader:EURUSD");
    assert_eq!(tick.bid, 1.09875);
    assert_eq!(tick.ask, 1.099);
    assert_eq!(tick.ts, 1_700_000_001);
}

#[tokio::test]
async fn a_quiet_ctrader_feed_keeps_the_supervisor_alive_without_ticks() {
    use ocd::{pricing::PriceSource, source::MarketSource};

    let (fake, url) = Fake::start(ACCESS).await;
    fake.quiet_on_subscribe();
    let source = ctrader_source(&url).await;
    let mut feed = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        source.stream(vec!["EURUSD".to_owned()]),
    )
    .await
    .expect("connect")
    .expect("stream");

    let line = tokio::time::timeout(std::time::Duration::from_secs(5), feed.recv())
        .await
        .expect("a keepalive line")
        .expect("a line")
        .expect("no error");
    assert!(source.parse(&line).is_none(), "not a tick: {line}");
    assert!(
        until(|| fake.frames().contains(&51)).await,
        "no wire heartbeat: {:?}",
        fake.frames()
    );
}

#[tokio::test]
async fn replacing_the_feed_closes_the_old_pump_instead_of_spinning_it() {
    use ocd::source::MarketSource;

    let (fake, url) = Fake::start(ACCESS).await;
    fake.quiet_on_subscribe();
    let source = ctrader_source(&url).await;
    let feed = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        source.stream(vec!["EURUSD".to_owned()]),
    )
    .await
    .expect("connect")
    .expect("stream");
    assert!(until(|| fake.active() == 1).await, "first feed not open");

    // A reconnect overwrites `CtraderSource::live`; the old pump's control
    // channel closes and it must end with its socket, not spin on `None`.
    let next = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        source.stream(vec!["EURUSD".to_owned()]),
    )
    .await
    .expect("connect")
    .expect("stream");
    assert!(
        until(|| fake.active() == 1).await,
        "old cTrader pump leaked: {} connections open",
        fake.active()
    );
    drop((feed, next));
}

#[tokio::test]
async fn a_dead_token_is_a_fatal_stream_error_the_supervisor_stops_on() {
    use ocd::pricing::PriceSource;

    let source = ctrader_source("ws://127.0.0.1:9").await;
    assert_eq!(
        source.fatal("ctrader token expired, re-authorize (CH_ACCESS_TOKEN_INVALID)"),
        Some("ctrader token expired, re-authorize")
    );
    // Anything else is a reconnect, not a dead credential.
    assert_eq!(source.fatal("cTrader socket: Connection reset"), None);
    // The instrument refresh reads the same marker, so the two tasks agree.
    assert_eq!(
        ocd::sources::fatal_status("ctrader token expired, re-authorize (x)"),
        Some("ctrader token expired, re-authorize")
    );
    assert_eq!(ocd::sources::fatal_status("cTrader socket: reset"), None);
}

#[tokio::test]
async fn an_invalidated_account_session_is_a_reconnect_not_a_dead_token() {
    use ocd::pricing::PriceSource;
    use ocd::source::MarketSource;

    let (fake, url) = Fake::start(ACCESS).await;
    fake.invalidate_on_subscribe();
    let source = ctrader_source(&url).await;
    let mut feed = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        source.stream(vec!["EURUSD".to_owned()]),
    )
    .await
    .expect("connect")
    .expect("stream");
    // The invalidation rides the live feed, so it arrives as a line, not as a
    // connect failure. The supervisor reconnects, and `authorize` refreshes
    // there; only a refused refresh is fatal.
    let error = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            match feed.recv().await {
                Some(Err(error)) => return error,
                Some(Ok(_)) => continue,
                None => panic!("the feed closed without an error"),
            }
        }
    })
    .await
    .expect("an event");
    assert!(error.contains("2147"), "{error}");
    assert_eq!(source.fatal(&error), None, "{error}");
}

#[tokio::test]
async fn a_refused_refresh_stops_the_feed_with_the_reauth_status() {
    use ocd::pricing::PriceSource;
    use ocd::source::MarketSource;

    let (fake, url) = Fake::start_refusing_refresh("tok-OTHER").await;
    let source = ctrader_source(&url).await;
    let error = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        source.stream(vec!["EURUSD".to_owned()]),
    )
    .await
    .expect("connect")
    .expect_err("the refresh is refused");
    assert!(error.contains("re-authorize"), "{error}");
    // Which is what the supervisor stores on the row and stops for.
    assert_eq!(
        source.fatal(&error),
        Some("ctrader token expired, re-authorize")
    );
    // One handshake, one refused refresh: no retry storm inside the client.
    assert_eq!(fake.frames(), [2100, 2149, 2173]);
}

#[tokio::test]
async fn a_limit_only_candle_request_asks_for_that_many_bars() {
    use ocd::source::MarketSource;

    let (fake, url) = Fake::start(ACCESS).await;
    let source = ctrader_source(&url).await;
    let to_ms = 1_742_000_000_000;
    let candles = source
        .candles(ocd::oanda::CandleRequest {
            instrument: "EURUSD".to_owned(),
            timeframe: "1h".to_owned(),
            limit: Some(100),
            from_ms: None,
            to_ms: Some(to_ms),
        })
        .await
        .expect("candles");
    assert!(candles.len() <= 2, "{candles:?}");
    let request = fake.trendbar_request();
    assert_eq!(request["period"], json!("H1"));
    assert_eq!(request["count"], json!(100));
    let from = request["fromTimestamp"].as_i64().expect("from");
    assert_eq!(to_ms - from, 100 * 60 * 60_000, "100 H1 bars of history");
}

/// 31.4/50.4: the pair written by a refresh must survive a process restart,
/// not just a second request in the same process. A new `AppState` and a new
/// secret store read the same database, and the feed starts with the stored
/// pair: no second `2173` on the wire.
#[tokio::test]
async fn a_restart_after_the_refresh_starts_the_feed_with_the_stored_pair() {
    let (fake, url) = Fake::start(FRESH_ACCESS).await;
    let (state, store) = state().await;
    state.set_ctrader_url(&url);
    let token = login(&state).await;
    // The row holds a dead token, so its first test refreshes and stores.
    let (status, created) = create_source(&state, &token, credential(ACCESS)).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let id = created["id"].as_str().expect("id").to_owned();
    let response = call(
        &state,
        request(
            Method::POST,
            &format!("/api/sources/{id}/test"),
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = text(response).await;
    assert_eq!(
        serde_json::from_str::<Value>(&body).expect("probe")["ok"],
        json!(true),
        "{body}"
    );
    assert_eq!(fake.frames(), [2100, 2149, 2173, 2149, 2102]);
    let (secret_id, user_id): (Option<String>, Option<i64>) =
        sqlx::query_as("SELECT secret_id, user_id FROM sources WHERE id = ?")
            .bind(&id)
            .fetch_one(&state.pool)
            .await
            .expect("row");
    let stored = store
        .get(user_id, secret_id.as_deref().expect("secret"))
        .await
        .expect("get")
        .expect("stored");
    assert!(stored.contains(FRESH_ACCESS), "{stored}");
    assert!(!stored.contains(ACCESS), "{stored}");

    // "Restart": a new state and a new store over the same database, as
    // `main` builds them from the same master key file.
    let restarted = AppState::new(state.pool.clone(), "secret").with_secrets(Some(Arc::new(
        SecretStore::for_tests([9_u8; 32], state.pool.clone()),
    )));
    restarted.set_ctrader_url(&url);
    let config = ocd::config::Config::from_lookup(|key| {
        (key == "OCD_PASSWORD").then(|| "secret".to_owned())
    })
    .expect("config");
    let mut feeds = ocd::wiring::Feeds::new();
    let installed = feeds.poll(&restarted, &config).await;
    assert_eq!(installed, [ocd::source::SourceId::Ctrader], "{installed:?}");
    for _ in 0..100 {
        if fake.frames().contains(&2116) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let frames = fake.frames();
    // Index 0..5 is the first process (including its one refresh); the
    // restarted feed starts at 5 and must go straight to the account list.
    assert!(
        !frames[5..].contains(&2173),
        "the restarted feed refreshed a pair it already stored: {frames:?}"
    );
    assert_eq!(&frames[5..10], [2100, 2149, 2102, 2114, 2116], "{frames:?}");
    assert_eq!(fake.tokens().last().map(String::as_str), Some(FRESH_ACCESS));
}

#[tokio::test]
async fn the_registry_row_installs_one_ctrader_feed() {
    let (fake, url) = Fake::start(ACCESS).await;
    let (state, _store) = state().await;
    state.set_ctrader_url(&url);
    let token = login(&state).await;
    let (status, created) = create_source(&state, &token, credential(ACCESS)).await;
    assert_eq!(status, StatusCode::OK, "{created}");

    let config = ocd::config::Config::from_lookup(|key| {
        (key == "OCD_PASSWORD").then(|| "secret".to_owned())
    })
    .expect("config");
    let mut feeds = ocd::wiring::Feeds::new();
    let installed = feeds.poll(&state, &config).await;
    assert_eq!(installed, [ocd::source::SourceId::Ctrader], "{installed:?}");
    // One instrument refresh and one supervisor.
    assert_eq!(feeds.running(), 2);

    // The list lands in the background: the row's feed authorized and asked
    // for the symbols, so a tab can resolve `ctrader:EURUSD` next.
    for _ in 0..100 {
        if fake.frames().contains(&2116) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(fake.frames().first(), Some(&2100), "{:?}", fake.frames());
    assert!(fake.frames().contains(&2116), "{:?}", fake.frames());
    assert_eq!(
        state.interest().instrument("ctrader:EURUSD").as_deref(),
        Some("EURUSD")
    );

    // 31.4: a spot event on the wire reaches the tick bus under the terminal
    // id, which is what alerts and the `/ws` fan-out read.
    assert_eq!(
        ocd::ctrader::default_watchlist(),
        [
            "ctrader:EURUSD",
            "ctrader:GBPUSD",
            "ctrader:USDJPY",
            "ctrader:XAUUSD",
            "ctrader:US500"
        ]
    );
    assert_eq!(
        state.interest().all_for(ocd::source::SourceId::Ctrader),
        ["EURUSD", "XAUUSD"],
        "the default list, cut to what the venue lists"
    );
    let tick = state.ticks().watch("ctrader:EURUSD");
    let mut seen = None;
    for _ in 0..200 {
        seen = tick.borrow().clone();
        if seen.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    let tick = seen.unwrap_or_else(|| panic!("no ctrader tick on the bus: {:?}", fake.frames()));
    assert_eq!(tick.bid, 1.09875);
    assert_eq!(tick.ask, 1.099);
}

/// 50.9: a row with its own symbol list streams exactly that list, and a later
/// change reaches the running feed as `2127`/`2129` deltas — the socket, the
/// handshake and the symbol list fetched at connect stay as they were.
#[tokio::test]
async fn a_changed_symbol_list_resubscribes_without_a_new_handshake() {
    use ocd::source::SourceId;

    let (fake, url) = Fake::start(ACCESS).await;
    let (state, _store) = state().await;
    state.set_ctrader_url(&url);
    let token = login(&state).await;
    let (status, created) = create_source(&state, &token, credential(ACCESS)).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let id = created["id"].as_str().expect("id").to_owned();

    // The row starts empty (the venue's defaults); pin it before the first
    // poll, while the venue's list is not cached yet.
    let response = call(
        &state,
        request(
            Method::PATCH,
            &format!("/api/sources/{id}"),
            Some(json!({ "symbols": ["ctrader:EURUSD"] })),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let pinned: Value = serde_json::from_str(&text(response).await).expect("row");
    assert_eq!(pinned["symbols"], json!(["ctrader:EURUSD"]));

    let config = ocd::config::Config::from_lookup(|key| {
        (key == "OCD_PASSWORD").then(|| "secret".to_owned())
    })
    .expect("config");
    let mut feeds = ocd::wiring::Feeds::new();
    feeds.poll(&state, &config).await;
    assert!(
        until(|| fake
            .spot_frames()
            .iter()
            .any(|(kind, body)| *kind == 2127 && body["symbolId"] == json!([1])))
        .await,
        "no EURUSD subscription: {:?} {:?}",
        fake.frames(),
        fake.spot_frames()
    );
    // The instrument refresh opens its own connection, so "no reconnect"
    // means these counts do not move from now on.
    let count = |kind: u16| fake.frames().iter().filter(|frame| **frame == kind).count();
    let handshakes = count(2100);
    let lists = count(2114);

    // Add XAUUSD: a 2127 for it, on the same socket.
    let response = call(
        &state,
        request(
            Method::PATCH,
            &format!("/api/sources/{id}"),
            Some(json!({ "symbols": ["ctrader:EURUSD", "ctrader:XAUUSD"] })),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    feeds.poll(&state, &config).await;
    assert!(
        until(|| fake
            .spot_frames()
            .iter()
            .any(|(kind, body)| *kind == 2127 && body["symbolId"] == json!([2])))
        .await,
        "no XAUUSD subscription: {:?} {:?}",
        fake.frames(),
        fake.spot_frames()
    );

    // Drop EURUSD: a 2129 for it. Still one handshake, one symbol list.
    let response = call(
        &state,
        request(
            Method::PATCH,
            &format!("/api/sources/{id}"),
            Some(json!({ "symbols": ["ctrader:XAUUSD"] })),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    feeds.poll(&state, &config).await;
    assert!(
        until(|| fake
            .spot_frames()
            .iter()
            .any(|(kind, body)| *kind == 2129 && body["symbolId"] == json!([1])))
        .await,
        "no EURUSD unsubscription: {:?} {:?}",
        fake.frames(),
        fake.spot_frames()
    );

    assert_eq!(
        count(2100),
        handshakes,
        "the feed reconnected: {:?}",
        fake.frames()
    );
    assert_eq!(
        count(2114),
        lists,
        "the symbol list was fetched again: {:?}",
        fake.frames()
    );
    assert_eq!(
        state.interest().all_for(SourceId::Ctrader),
        ["XAUUSD"],
        "the base set follows the row"
    );
}

/// 69.11 (2): the price feed is one per box, so it belongs to the owner.
/// Another user's cTrader account must not become the shared feed's source.
#[tokio::test]
async fn a_second_users_ctrader_account_does_not_feed_the_box() {
    let (state, _store) = state().await;
    let owner_token = login(&state).await;
    let (status, body) = create(&state, &owner_token, credential("row-access")).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let second = ocd::users::create_user(&state.pool, "second", "pw2")
        .await
        .expect("second user");
    sqlx::query("UPDATE accounts SET user_id = ? WHERE platform = 'ctrader'")
        .bind(second)
        .execute(&state.pool)
        .await
        .expect("reassign");

    // The owner has no cTrader account any more, and the environment is not
    // configured here: the feed has nothing rather than the other user's pair.
    let env = |_: &str| None;
    let found = accounts::ctrader_credentials(&state, env).await;
    assert!(
        found.is_empty(),
        "the shared feed took a second user's credentials: {}",
        found.len()
    );
}

// 57.1 — cTrader orders against the same fake venue.
//
// The real `BrokerAdapter` runs the whole handshake: app auth, account list,
// account auth, symbols, the trader row, the assets, one reconcile, then
// `2106`/`2108`/`2109`/`2110`/`2111`. Claims: the same client order id is sent
// once, a fill becomes an event with the terminal's symbol, an amend picks the
// order or the position namespace, a partial close carries the volume, a
// refusal is an error with the venue's code, and a live account never reaches
// the wire.

use oc_core::broker::{
    BrokerAdapter, BrokerError, BrokerEvent, CloseReason, OrderIntent, OrderPatch, OrderStatus,
    OrderType, PartClose, Side, UnknownResolution,
};
use ocd::ctrader_broker::{CtraderBroker, UnknownStore};

fn order_intent(kind: OrderType, price: Option<f64>) -> OrderIntent {
    OrderIntent {
        symbol: "ctrader:EURUSD".to_owned(),
        side: Side::Buy,
        kind,
        lots: 0.5,
        price,
        stop: Some(1.09),
        take: Some(1.10),
    }
}

async fn adapter(url: &str, access: &str, live: bool) -> Arc<Mutex<CtraderBroker>> {
    let mut fields = credential(access);
    if live {
        fields["environment"] = json!("live");
    }
    let credentials = ocd::ctrader::Credentials::from_fields(fields.as_object().expect("object"))
        .expect("parses");
    let broker = CtraderBroker::open(
        url,
        &credentials,
        "ctrader:",
        &ocd::net::Route::direct(),
        None,
        None,
    )
    .await
    .expect("the order session opens");
    Arc::new(Mutex::new(broker))
}

/// The 36.1 trait is synchronous, the venue is not: a write runs on
/// `spawn_blocking`, exactly as the routes call it.
async fn on_wire<T: Send + 'static>(
    broker: &Arc<Mutex<CtraderBroker>>,
    call: impl FnOnce(&mut CtraderBroker) -> T + Send + 'static,
) -> T {
    let broker = broker.clone();
    tokio::task::spawn_blocking(move || call(&mut broker.lock().expect("broker")))
        .await
        .expect("the blocking call finished")
}

/// The handshake the trait's reads need: the account, its balance, one
/// position and one working order.
#[tokio::test]
async fn the_order_session_opens_with_the_account_its_balance_and_one_reconcile() {
    let (fake, url) = Fake::start(ACCESS).await;
    let broker = adapter(&url, ACCESS, false).await;
    let adapter = broker.lock().expect("broker");

    assert_eq!(adapter.accounts().len(), 2, "every account the token sees");
    assert_eq!(adapter.accounts()[0].id, "4242");
    assert_eq!(adapter.accounts()[0].currency, "USD");
    assert_eq!(adapter.accounts()[0].label, "Pepperstone");
    let balance = adapter.balance("4242").expect("balance");
    assert_eq!(balance.balance, 1000.0);
    assert_eq!(balance.margin_used, 12.5);
    assert_eq!(balance.free_margin, 987.5);
    assert_eq!(
        adapter.capabilities().mode,
        oc_core::broker::AccountingMode::Netting
    );
    assert!(adapter.capabilities().partial_close);
    assert!(adapter.capabilities().modify_sl_tp);
    assert!(!adapter.simulated());

    let positions = adapter.positions("4242");
    assert_eq!(positions.len(), 1);
    assert_eq!(positions[0].id, "9001");
    // The terminal's own id, the same one an order event carries.
    assert_eq!(positions[0].symbol, "ctrader:EURUSD");
    assert_eq!(positions[0].lots, 0.5);
    assert_eq!(positions[0].side, Side::Buy);
    assert_eq!(positions[0].entry, 1.0955);
    assert_eq!(positions[0].stop, Some(1.09));
    assert_eq!(positions[0].opened_at, 1_700_000_000);
    let orders = adapter.orders("4242");
    assert_eq!(orders[0].id, "7001");
    assert_eq!(orders[0].kind, OrderType::Limit);
    assert_eq!(orders[0].lots, 0.1);
    assert_eq!(orders[0].price, Some(1.2));
    assert_eq!(orders[0].idempotency_key, "seed-1");
    // Another account is not this adapter's: no rows, no balance.
    assert!(adapter.positions("4343").is_empty());
    assert!(adapter.balance("4343").is_none());
    drop(adapter);
    // The handshake asked for the trader row, the assets and one reconcile.
    for kind in [2121u16, 2112, 2124] {
        assert!(fake.frames().contains(&kind), "{kind} was never sent");
    }
}

/// 57.1: the same client order id is sent once; a repeat answers from the
/// adapter instead of the venue, and the fill is one event.
#[tokio::test]
async fn an_order_is_sent_once_per_client_order_id() {
    let (fake, url) = Fake::start(ACCESS).await;
    let broker = adapter(&url, ACCESS, false).await;

    let first = on_wire(&broker, |adapter| {
        adapter.place("4242", &order_intent(OrderType::Market, None), "key-a")
    })
    .await
    .expect("placed");
    assert_eq!(first.order_id, "7100");
    assert_eq!(first.status, OrderStatus::Filled);
    assert_eq!(first.filled_price, Some(1.1001));

    let again = on_wire(&broker, |adapter| {
        adapter.place("4242", &order_intent(OrderType::Market, None), "key-a")
    })
    .await
    .expect("repeat");
    assert_eq!(again, first, "a repeat must answer the first ack");
    assert_eq!(
        fake.order_bodies(2106).len(),
        1,
        "the venue saw the same key twice"
    );

    let events = broker.lock().expect("broker").events();
    assert_eq!(events.len(), 1);
    match &events[0] {
        BrokerEvent::Filled {
            order_id,
            position_id,
            symbol,
            side,
            price,
            lots,
            commission,
            swap,
            costs_unknown,
            entry_time_unknown,
            ts,
        } => {
            assert_eq!(*swap, 0.0);
            assert!(!costs_unknown, "the entry deal states its commission");
            assert!(!entry_time_unknown, "an opening deal states its entry time");
            assert_eq!(order_id, "7100");
            assert_eq!(position_id.as_deref(), Some("9100"));
            assert_eq!(symbol, "ctrader:EURUSD");
            assert_eq!(*side, Side::Buy);
            assert_eq!(*price, 1.1001);
            assert_eq!(*lots, 0.5);
            assert_eq!(*commission, 3.5);
            assert_eq!(*ts, 1_700_000_001);
        }
        other => panic!("{other:?}"),
    }
    // The request carried the key and the volume; a market order cannot carry
    // its protection, so that went on the position the fill opened.
    let sent = &fake.order_bodies(2106)[0];
    assert_eq!(sent["clientOrderId"], json!("key-a"));
    assert_eq!(sent["volume"], json!(5_000_000));
    assert_eq!(sent["symbolId"], json!(1));
    assert_eq!(sent["ctidTraderAccountId"], json!(4242));
    assert_eq!(sent["orderType"], json!(1));
    assert_eq!(sent["tradeSide"], json!(1));
    assert!(sent.get("limitPrice").is_none());
    assert!(sent.get("stopLoss").is_none(), "a market order takes no SL");
    assert!(sent.get("takeProfit").is_none());
    let fix = &fake.order_bodies(2110)[0];
    assert_eq!(fix["positionId"], json!(9100));
    assert_eq!(fix["stopLoss"], json!(1.09));
    assert_eq!(fix["takeProfit"], json!(1.10));
    assert_eq!(
        broker.lock().expect("broker").events().len(),
        0,
        "a drained event must not repeat"
    );
}

/// A request the venue cannot take never reaches the wire.
#[tokio::test]
async fn a_bad_order_is_refused_before_the_wire() {
    let (fake, url) = Fake::start(ACCESS).await;
    let broker = adapter(&url, ACCESS, false).await;

    let mut limit = order_intent(OrderType::Limit, None);
    limit.price = None;
    assert!(on_wire(&broker, move |adapter| adapter
        .place("4242", &limit, "key-l"))
    .await
    .is_err());
    assert!(on_wire(&broker, |adapter| {
        let mut zero = order_intent(OrderType::Market, None);
        zero.lots = 0.0;
        adapter.place("4242", &zero, "key-z")
    })
    .await
    .is_err());
    // XAU/USD is listed with lotSize 100: 0.5 lots is 50 of its cents.
    assert!(on_wire(&broker, |adapter| {
        let mut gold = order_intent(OrderType::Market, None);
        gold.symbol = "ctrader:XAUUSD".to_owned();
        adapter.place("4242", &gold, "key-x")
    })
    .await
    .is_ok());
    let missing = on_wire(&broker, |adapter| {
        let mut order = order_intent(OrderType::Market, None);
        order.symbol = "ctrader:XYZUSD".to_owned();
        adapter.place("4242", &order, "key-m")
    })
    .await;
    match missing {
        Err(BrokerError::Rejected(reason)) => assert!(reason.contains("XYZUSD"), "{reason}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        on_wire(&broker, |adapter| adapter.place(
            "4343",
            &order_intent(OrderType::Market, None),
            "key-o"
        ))
        .await,
        Err(BrokerError::UnknownAccount)
    );
    assert_eq!(fake.order_bodies(2106).len(), 1, "only the listed symbol");
}

/// The amend namespace: by order id it is `2109`, by position id `2110`.
#[tokio::test]
async fn an_amend_picks_the_order_or_the_position_message() {
    let (fake, url) = Fake::start(ACCESS).await;
    let broker = adapter(&url, ACCESS, false).await;

    on_wire(&broker, |adapter| {
        adapter
            .modify(
                "4242",
                "7001",
                &OrderPatch {
                    price: Some(1.19),
                    ..OrderPatch::default()
                },
            )
            .expect("amend the order");
        adapter
            .modify(
                "4242",
                "9001",
                &OrderPatch {
                    stop: Some(1.08),
                    take: Some(1.12),
                    ..OrderPatch::default()
                },
            )
            .expect("amend the position");
    })
    .await;

    let orders = fake.order_bodies(2109);
    assert_eq!(orders.len(), 1);
    assert_eq!(orders[0]["orderId"], json!(7001));
    assert_eq!(orders[0]["limitPrice"], json!(1.19));
    let positions = fake.order_bodies(2110);
    assert_eq!(positions.len(), 1);
    assert_eq!(positions[0]["positionId"], json!(9001));
    assert_eq!(positions[0]["stopLoss"], json!(1.08));
    assert_eq!(positions[0]["takeProfit"], json!(1.12));
    // An id the venue never showed is not amended on a guess.
    assert_eq!(
        on_wire(&broker, |adapter| adapter.modify(
            "4242",
            "1234",
            &OrderPatch {
                stop: Some(1.0),
                ..OrderPatch::default()
            }
        ))
        .await,
        Err(BrokerError::UnknownOrder)
    );
    assert_eq!(fake.order_bodies(2109).len(), 1);
    assert_eq!(fake.order_bodies(2110).len(), 1);
}

/// 70.26 (1): amending one level keeps the other, and an order amend sends
/// price, stop, take and volume together because the venue removes whatever
/// the request leaves out.
#[tokio::test]
async fn an_amend_keeps_both_levels_and_the_orders_price_and_volume() {
    let (fake, url) = Fake::start_stateful(ACCESS, 0).await;
    {
        let mut book = fake.book.lock().expect("book");
        book.positions.push(BookPosition {
            id: 9001,
            symbol_id: 1,
            side: 1,
            volume: 5_000_000,
            price: 1.0955,
            stop: Some(1.09),
            take: Some(1.10),
            opened_ms: 1_700_000_000_000,
            client_order_id: Some("seed-position".to_owned()),
        });
        book.orders.push(BookOrder {
            id: 7001,
            symbol_id: 1,
            side: 2,
            order_type: 2,
            volume: 1_000_000,
            price: Some(1.20),
            stop: Some(1.21),
            take: Some(1.19),
            status: 1,
            created_ms: 1_700_000_000_000,
            client_order_id: "seed-order".to_owned(),
        });
    }
    let broker = adapter(&url, ACCESS, false).await;

    on_wire(&broker, |adapter| {
        adapter.modify(
            "4242",
            "9001",
            &OrderPatch {
                take: Some(1.12),
                ..OrderPatch::default()
            },
        )
    })
    .await
    .expect("move the take");
    let body = fake.order_bodies(2110).pop().expect("position amend");
    assert_eq!(body["stopLoss"], json!(1.09), "{body}");
    assert_eq!(body["takeProfit"], json!(1.12), "{body}");
    {
        let book = fake.book.lock().expect("book");
        let position = book
            .positions
            .iter()
            .find(|row| row.id == 9001)
            .expect("position");
        assert_eq!(position.stop, Some(1.09));
        assert_eq!(position.take, Some(1.12));
    }

    on_wire(&broker, |adapter| {
        adapter.modify(
            "4242",
            "9001",
            &OrderPatch {
                stop: Some(1.08),
                ..OrderPatch::default()
            },
        )
    })
    .await
    .expect("move the stop");
    let body = fake.order_bodies(2110).pop().expect("position amend");
    assert_eq!(body["stopLoss"], json!(1.08), "{body}");
    assert_eq!(body["takeProfit"], json!(1.12), "{body}");

    on_wire(&broker, |adapter| {
        adapter.modify(
            "4242",
            "7001",
            &OrderPatch {
                take: Some(1.15),
                ..OrderPatch::default()
            },
        )
    })
    .await
    .expect("move the order take");
    let body = fake.order_bodies(2109).pop().expect("order amend");
    assert_eq!(body["limitPrice"], json!(1.20), "{body}");
    assert_eq!(body["stopLoss"], json!(1.21), "{body}");
    assert_eq!(body["takeProfit"], json!(1.15), "{body}");
    assert_eq!(body["volume"], json!(1_000_000), "{body}");
    let book = fake.book.lock().expect("book");
    let order = book
        .orders
        .iter()
        .find(|row| row.id == 7001)
        .expect("order");
    assert_eq!(order.price, Some(1.20));
    assert_eq!(order.stop, Some(1.21));
    assert_eq!(order.take, Some(1.15));
    assert_eq!(order.volume, 1_000_000);
}

/// A cancel reaches `2108` with the order id and becomes one event.
#[tokio::test]
async fn a_cancel_names_the_order() {
    let (fake, url) = Fake::start(ACCESS).await;
    let broker = adapter(&url, ACCESS, false).await;
    on_wire(&broker, |adapter| adapter.cancel("4242", "7001"))
        .await
        .expect("cancel");
    assert_eq!(fake.order_bodies(2108)[0]["orderId"], json!(7001));
    let events = broker.lock().expect("broker").events();
    match events.as_slice() {
        [BrokerEvent::Cancelled { order_id, .. }] => assert_eq!(order_id, "7001"),
        other => panic!("{other:?}"),
    }
}

/// A partial close carries the volume it closes, and the event says partial.
#[tokio::test]
async fn a_partial_close_carries_its_volume() {
    let (fake, url) = Fake::start(ACCESS).await;
    let broker = adapter(&url, ACCESS, false).await;
    on_wire(&broker, |adapter| {
        adapter.close(
            "4242",
            &PartClose {
                position_id: "9001".to_owned(),
                lots: 0.2,
            },
        )
    })
    .await
    .expect("close");
    let sent = &fake.order_bodies(2111)[0];
    assert_eq!(sent["positionId"], json!(9001));
    assert_eq!(sent["volume"], json!(2_000_000));
    let events = broker.lock().expect("broker").events();
    match events.as_slice() {
        [BrokerEvent::Closed {
            position_id,
            lots,
            reason,
            price,
            ..
        }] => {
            assert_eq!(position_id, "9001");
            assert_eq!(*lots, 0.2);
            assert_eq!(*reason, CloseReason::Partial);
            assert_eq!(*price, 1.11);
        }
        other => panic!("{other:?}"),
    }
    // Closing more than the position holds is refused before the wire.
    assert_eq!(
        on_wire(&broker, |adapter| adapter.close(
            "4242",
            &PartClose {
                position_id: "9001".to_owned(),
                lots: 5.0
            }
        ))
        .await,
        Err(BrokerError::TooLarge)
    );
}

/// 70.17: the closing deal's own swap and commission reach the event.
#[tokio::test]
async fn a_close_reads_the_venues_swap_and_commission() {
    let (fake, url) = Fake::start(ACCESS).await;
    *fake.close_costs.lock().expect("close costs") = (Some(-200), Some(-300));
    let broker = adapter(&url, ACCESS, false).await;
    on_wire(&broker, |adapter| {
        adapter.close(
            "4242",
            &PartClose {
                position_id: "9001".to_owned(),
                lots: 0.2,
            },
        )
    })
    .await
    .expect("close");
    let events = broker.lock().expect("broker").events();
    match events.as_slice() {
        [BrokerEvent::Closed {
            commission,
            swap,
            costs_unknown,
            ..
        }] => {
            assert_eq!(*commission, 2.0);
            assert_eq!(*swap, 3.0, "a negative swap is a charge");
            assert!(!costs_unknown);
        }
        other => panic!("{other:?}"),
    }
}

/// 70.26 (4): commission keeps the venue's sign — a rebate is a credit, not
/// another cost — on both the entry and the closing deal.
#[tokio::test]
async fn a_rebate_deal_keeps_its_credit_sign() {
    let (fake, url) = Fake::start(ACCESS).await;
    *fake.fill_commission.lock().expect("fill commission") = 150;
    *fake.close_costs.lock().expect("close costs") = (Some(150), Some(-300));
    let broker = adapter(&url, ACCESS, false).await;
    on_wire(&broker, |adapter| {
        adapter.place("4242", &order_intent(OrderType::Market, None), "key-rebate")
    })
    .await
    .expect("placed");
    on_wire(&broker, |adapter| {
        adapter.close(
            "4242",
            &PartClose {
                position_id: "9001".to_owned(),
                lots: 0.5,
            },
        )
    })
    .await
    .expect("closed");
    let events = broker.lock().expect("broker").events();
    match events.as_slice() {
        [BrokerEvent::Filled { commission, .. }, BrokerEvent::Closed {
            commission: close_commission,
            swap,
            ..
        }] => {
            assert_eq!(*commission, -1.5, "an entry rebate must be a credit");
            assert_eq!(*close_commission, -1.5, "a closing rebate must be a credit");
            assert_eq!(*swap, 3.0, "a negative swap is still a charge");
        }
        other => panic!("{other:?}"),
    }
}

/// 70.17: a deal with a commission and no swap leaves the swap unknown, never
/// a free overnight.
#[tokio::test]
async fn a_close_with_only_a_commission_is_flagged_unknown() {
    let (fake, url) = Fake::start(ACCESS).await;
    *fake.close_costs.lock().expect("close costs") = (Some(-200), None);
    let broker = adapter(&url, ACCESS, false).await;
    on_wire(&broker, |adapter| {
        adapter.close(
            "4242",
            &PartClose {
                position_id: "9001".to_owned(),
                lots: 0.2,
            },
        )
    })
    .await
    .expect("close");
    let events = broker.lock().expect("broker").events();
    match events.as_slice() {
        [BrokerEvent::Closed {
            commission,
            swap,
            costs_unknown,
            ..
        }] => {
            assert_eq!(*commission, 2.0);
            assert_eq!(*swap, 0.0);
            assert!(costs_unknown, "a missing swap is unknown, not zero");
        }
        other => panic!("{other:?}"),
    }
}

/// 70.17: a deal that states neither cost is unknown, not a free close.
#[tokio::test]
async fn a_close_without_costs_is_flagged_unknown() {
    let (fake, url) = Fake::start(ACCESS).await;
    *fake.close_costs.lock().expect("close costs") = (None, None);
    let broker = adapter(&url, ACCESS, false).await;
    on_wire(&broker, |adapter| {
        adapter.close(
            "4242",
            &PartClose {
                position_id: "9001".to_owned(),
                lots: 0.2,
            },
        )
    })
    .await
    .expect("close");
    let events = broker.lock().expect("broker").events();
    match events.as_slice() {
        [BrokerEvent::Closed {
            commission,
            swap,
            costs_unknown,
            ..
        }] => {
            assert_eq!(*commission, 0.0);
            assert_eq!(*swap, 0.0);
            assert!(costs_unknown, "no stated costs is unknown");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(fake.order_bodies(2111).len(), 1);
}

/// The venue's refusal is an error carrying its code and a broker event.
#[tokio::test]
async fn a_refused_order_is_an_error_with_the_venues_code() {
    let (fake, url) = Fake::start(ACCESS).await;
    fake.refuse_orders();
    let broker = adapter(&url, ACCESS, false).await;
    let error = on_wire(&broker, |adapter| {
        adapter.place("4242", &order_intent(OrderType::Market, None), "key-b")
    })
    .await
    .expect_err("refused");
    match error {
        BrokerError::Rejected(reason) => {
            assert!(reason.contains("TRADING_DISABLED"), "{reason}");
            assert!(reason.contains("the market is closed"), "{reason}");
        }
        other => panic!("{other:?}"),
    }
    let events = broker.lock().expect("broker").events();
    assert!(
        events.iter().any(|event| matches!(
            event,
            BrokerEvent::Rejected { idempotency_key, reason, .. }
                if idempotency_key == "key-b"
                    && reason.contains("TRADING_DISABLED")
                    && reason.contains("the market is closed")
        )),
        "{events:?}"
    );
    // A refused key is not remembered: the retry really asks again.
    let retry = on_wire(&broker, |adapter| {
        adapter.place("4242", &order_intent(OrderType::Market, None), "key-b")
    })
    .await;
    match retry {
        Err(BrokerError::Rejected(reason)) => {
            assert!(reason.contains("TRADING_DISABLED"), "{reason}");
            assert!(reason.contains("the market is closed"), "{reason}");
        }
        other => panic!("retry was not refused: {other:?}"),
    }
    assert_eq!(fake.order_bodies(2106).len(), 2);
}

/// 57.1: a live account is read-only until 57.7 — refused before the wire.
#[tokio::test]
async fn a_live_account_never_reaches_the_wire() {
    let (fake, url) = Fake::start(ACCESS).await;
    let broker = adapter(&url, ACCESS, true).await;
    // The live row of the account list is the one that was picked.
    assert!(broker.lock().expect("broker").balance("4343").is_some());
    for result in [
        on_wire(&broker, |adapter| {
            adapter
                .place("4343", &order_intent(OrderType::Market, None), "key-c")
                .map(|_| ())
        })
        .await,
        on_wire(&broker, |adapter| {
            adapter.modify(
                "4343",
                "7001",
                &OrderPatch {
                    stop: Some(1.0),
                    ..OrderPatch::default()
                },
            )
        })
        .await,
        on_wire(&broker, |adapter| adapter.cancel("4343", "7001")).await,
        on_wire(&broker, |adapter| {
            adapter.close(
                "4343",
                &PartClose {
                    position_id: "9001".to_owned(),
                    lots: 0.1,
                },
            )
        })
        .await,
    ] {
        match result {
            Err(BrokerError::Rejected(reason)) => assert!(reason.contains("57.7"), "{reason}"),
            other => panic!("{other:?}"),
        }
    }
    for kind in [2106u16, 2108, 2109, 2110, 2111] {
        assert!(fake.order_bodies(kind).is_empty(), "{kind} was sent");
    }
}

/// 57.1: the account pushes a deposit and a stop-out while our order is in
/// flight. Neither names our order, so neither is its answer and neither
/// becomes an event.
#[tokio::test]
async fn an_unrelated_execution_event_is_not_the_answer() {
    let (fake, url) = Fake::start(ACCESS).await;
    fake.with_noise();
    let broker = adapter(&url, ACCESS, false).await;
    let ack = on_wire(&broker, |adapter| {
        adapter.place("4242", &order_intent(OrderType::Market, None), "key-n")
    })
    .await
    .expect("placed despite the noise");
    assert_eq!(ack.order_id, "7100");
    assert_eq!(ack.status, OrderStatus::Filled);
    assert_eq!(ack.filled_price, Some(1.1001));

    let events = broker.lock().expect("broker").events();
    assert_eq!(events.len(), 1, "{events:?}");
    match &events[0] {
        BrokerEvent::Filled {
            order_id, price, ..
        } => {
            assert_eq!(order_id, "7100");
            assert_eq!(*price, 1.1001, "the deposit's price is not the fill's");
        }
        other => panic!("{other:?}"),
    }
}

/// 57.1: the venue accepts an order first and fills it in a second frame. The
/// ack must describe the fill, and the accepted step is not a second event.
#[tokio::test]
async fn an_accepted_order_is_read_through_to_the_fill() {
    let (fake, url) = Fake::start(ACCESS).await;
    fake.with_acceptance();
    let broker = adapter(&url, ACCESS, false).await;
    let ack = on_wire(&broker, |adapter| {
        adapter.place("4242", &order_intent(OrderType::Market, None), "key-acc")
    })
    .await
    .expect("filled");
    assert_eq!(ack.status, OrderStatus::Filled);
    assert_eq!(ack.filled_price, Some(1.1001));
    let events = broker.lock().expect("broker").events();
    assert_eq!(events.len(), 1, "{events:?}");
    match &events[0] {
        BrokerEvent::Filled {
            lots, commission, ..
        } => {
            assert_eq!(*lots, 0.5);
            assert_eq!(*commission, 3.5);
        }
        other => panic!("{other:?}"),
    }
}

/// 57.1: the ids an order returns can be amended and closed at once — the
/// snapshot is not the handshake's stale copy. A closing deal's commission is
/// the one in `closePositionDetail`.
#[tokio::test]
async fn an_order_the_adapter_returned_can_be_amended_and_closed() {
    let (fake, url) = Fake::start(ACCESS).await;
    let broker = adapter(&url, ACCESS, false).await;
    on_wire(&broker, |adapter| {
        adapter.place("4242", &order_intent(OrderType::Market, None), "key-a")
    })
    .await
    .expect("placed");

    on_wire(&broker, |adapter| {
        adapter.modify(
            "4242",
            "9100",
            &OrderPatch {
                stop: Some(1.08),
                ..OrderPatch::default()
            },
        )
    })
    .await
    .expect("the position the fill opened is amendable");
    let amend = &fake.order_bodies(2110);
    assert_eq!(amend.last().expect("amend")["positionId"], json!(9100));
    assert_eq!(amend.last().expect("amend")["stopLoss"], json!(1.08));

    on_wire(&broker, |adapter| {
        adapter.close(
            "4242",
            &PartClose {
                position_id: "9100".to_owned(),
                lots: 0.2,
            },
        )
    })
    .await
    .expect("closable");
    assert_eq!(
        fake.order_bodies(2111).last().expect("close")["volume"],
        json!(2_000_000)
    );

    let events = broker.lock().expect("broker").events();
    assert_eq!(events.len(), 2, "{events:?}");
    match &events[1] {
        BrokerEvent::Closed {
            position_id,
            lots,
            reason,
            price,
            commission,
            ..
        } => {
            assert_eq!(position_id, "9100");
            assert_eq!(*lots, 0.2);
            assert_eq!(*reason, CloseReason::Partial);
            assert_eq!(*price, 1.11);
            assert_eq!(*commission, 2.0, "the closing deal's own commission");
        }
        other => panic!("{other:?}"),
    }
    // What is left is what a second close is measured against.
    assert_eq!(
        on_wire(&broker, |adapter| adapter.close(
            "4242",
            &PartClose {
                position_id: "9100".to_owned(),
                lots: 0.5
            }
        ))
        .await,
        Err(BrokerError::TooLarge)
    );
}

/// 57.1: a key remembers its intent, so reusing it for another order is named
/// instead of answering the first ack.
#[tokio::test]
async fn the_same_key_with_another_order_is_a_reuse_mismatch() {
    let (fake, url) = Fake::start(ACCESS).await;
    let broker = adapter(&url, ACCESS, false).await;
    let first = on_wire(&broker, |adapter| {
        adapter.place("4242", &order_intent(OrderType::Market, None), "key-r")
    })
    .await
    .expect("placed");
    assert_eq!(
        on_wire(&broker, |adapter| adapter.place(
            "4242",
            &order_intent(OrderType::Market, None),
            "key-r"
        ))
        .await,
        Ok(first.clone()),
        "the same order answers the first ack"
    );
    let mut other = order_intent(OrderType::Market, None);
    other.lots = 0.4;
    assert_eq!(
        on_wire(&broker, move |adapter| adapter
            .place("4242", &other, "key-r"))
        .await,
        Err(BrokerError::IdempotencyReuseMismatch)
    );
    assert_eq!(
        fake.order_bodies(2106).len(),
        1,
        "the venue saw a second order"
    );
}

/// 57.1: an amend can carry a new volume, and an amend that changes nothing —
/// or a price on a position — is refused before the wire.
#[tokio::test]
async fn an_amend_carries_the_volume_and_nothing_sends_nothing() {
    let (fake, url) = Fake::start(ACCESS).await;
    let broker = adapter(&url, ACCESS, false).await;
    on_wire(&broker, |adapter| {
        adapter.modify(
            "4242",
            "7001",
            &OrderPatch {
                price: Some(1.19),
                lots: Some(0.2),
                ..OrderPatch::default()
            },
        )
    })
    .await
    .expect("amend");
    let sent = &fake.order_bodies(2109)[0];
    assert_eq!(sent["limitPrice"], json!(1.19));
    assert_eq!(
        sent["volume"],
        json!(2_000_000),
        "lots are the symbols cents"
    );

    for patch in [
        OrderPatch::default(),
        OrderPatch {
            price: Some(1.0),
            ..OrderPatch::default()
        },
    ] {
        assert!(on_wire(&broker, move |adapter| {
            adapter.modify("4242", "9001", &patch)
        })
        .await
        .is_err());
    }
    assert!(on_wire(&broker, |adapter| adapter.modify(
        "4242",
        "7001",
        &OrderPatch::default()
    ))
    .await
    .is_err());
    assert_eq!(fake.order_bodies(2109).len(), 1, "an empty amend went out");
    assert!(fake.order_bodies(2110).is_empty(), "a price went to 2110");
}

/// 57.1: a pending order rests at the venue, so its answer is the acceptance
/// and the ack says Working — not a twenty-second wait for a fill.
#[tokio::test]
async fn a_pending_order_is_answered_by_its_acceptance() {
    let (fake, url) = Fake::start(ACCESS).await;
    let broker = adapter(&url, ACCESS, false).await;
    let ack = on_wire(&broker, |adapter| {
        adapter.place("4242", &order_intent(OrderType::Limit, Some(1.05)), "key-l")
    })
    .await
    .expect("accepted");
    assert_eq!(ack.order_id, "7100");
    assert_eq!(ack.status, OrderStatus::Working);
    assert!(ack.filled_price.is_none(), "a resting order has no fill");
    // A limit order carries its protection in the request itself.
    let sent = &fake.order_bodies(2106)[0];
    assert_eq!(sent["limitPrice"], json!(1.05));
    assert_eq!(sent["stopLoss"], json!(1.09));
    assert!(fake.order_bodies(2110).is_empty(), "no position was opened");
    let mut adapter = broker.lock().expect("broker");
    let placed = adapter
        .orders("4242")
        .into_iter()
        .find(|row| row.id == "7100")
        .expect("the resting order is in the book");
    assert_eq!(placed.status, OrderStatus::Working);
    assert!(adapter.events().is_empty());
}

/// 70.24 (6): the fill happened but the venue refused its stop and take. The
/// order is still a success: the response names it "open without protection"
/// with the position id, and the book does not invent protection.
#[tokio::test]
async fn a_refused_protection_leaves_a_naked_position_and_a_known_key() {
    let (fake, url) = Fake::start(ACCESS).await;
    fake.refuse_protection();
    let broker = adapter(&url, ACCESS, false).await;
    let ack = on_wire(&broker, |adapter| {
        adapter.place("4242", &order_intent(OrderType::Market, None), "key-p")
    })
    .await
    .expect("a naked fill is not an order failure");
    assert_eq!(ack.status, OrderStatus::Filled);
    let json = serde_json::to_value(&ack).expect("ack json");
    assert_eq!(json["warning"], json!("open without protection"), "{json}");
    assert_eq!(json["position_id"], json!("9100"), "{json}");
    let reason = json["warning_reason"].as_str().unwrap_or_default();
    assert!(reason.contains("INVALID_STOP_LOSS"), "{reason}");
    {
        let mut adapter = broker.lock().expect("broker");
        let positions = adapter.positions("4242");
        let opened = positions
            .iter()
            .find(|row| row.id == "9100")
            .expect("the fill still opened the position");
        assert_eq!(opened.stop, None, "the book claims a stop it has not");
        assert_eq!(opened.take, None);
        let events = adapter.events();
        assert!(
            events
                .iter()
                .all(|event| !matches!(event, BrokerEvent::Rejected { .. })),
            "a filled order was journaled as rejected: {events:?}"
        );
    }
    // The key remembers the order, so a retry cannot send a second one.
    let again = on_wire(&broker, |adapter| {
        adapter.place("4242", &order_intent(OrderType::Market, None), "key-p")
    })
    .await
    .expect("the known key replays its ack");
    assert_eq!(again.status, OrderStatus::Filled);
    let again_json = serde_json::to_value(&again).expect("ack json");
    assert_eq!(
        again_json["warning"],
        json!("open without protection"),
        "the replay lost the warning"
    );
    assert_eq!(
        again_json["position_id"],
        json!("9100"),
        "the replay lost the position id"
    );
    assert_eq!(
        fake.order_bodies(2106).len(),
        1,
        "the retry reached the venue"
    );
}

/// 57.1: the venue took the order and died before answering. The outcome is
/// unknown, the API says so, and the key is kept: a retry is refused instead
/// of placing a second order.
#[tokio::test]
async fn a_lost_answer_is_not_a_refusal_and_keeps_the_key() {
    let (fake, url) = Fake::start(ACCESS).await;
    fake.drop_next_order();
    let broker = adapter(&url, ACCESS, false).await;
    let error = on_wire(&broker, |adapter| {
        adapter.place("4242", &order_intent(OrderType::Market, None), "key-x")
    })
    .await
    .expect_err("no answer");
    assert!(
        matches!(error, BrokerError::UnknownOutcome(_)),
        "a lost answer was reported as a refusal: {error:?}"
    );
    let again = on_wire(&broker, |adapter| {
        adapter.place("4242", &order_intent(OrderType::Market, None), "key-x")
    })
    .await;
    assert!(
        matches!(again, Err(BrokerError::UnknownOutcome(_))),
        "the retry answered {again:?}"
    );
    assert_eq!(fake.order_bodies(2106).len(), 1, "a second order was sent");
}

/// 70.26 (3): a socket error on the write itself is not the venue's refusal:
/// the outcome is unknown and the key stays in flight, so a retry cannot send
/// a second order.
#[tokio::test]
async fn a_failed_order_write_is_unknown_and_keeps_the_key() {
    let (fake, url) = Fake::start(ACCESS).await;
    let broker = adapter(&url, ACCESS, false).await;
    fake.reset_after_next_auth();
    let error = on_wire(&broker, |adapter| {
        adapter.place("4242", &order_intent(OrderType::Market, None), "key-write")
    })
    .await
    .expect_err("the write failed");
    assert!(
        matches!(error, BrokerError::UnknownOutcome(_)),
        "a failed write was reported as a refusal: {error:?}"
    );
    let again = on_wire(&broker, |adapter| {
        adapter.place("4242", &order_intent(OrderType::Market, None), "key-write")
    })
    .await;
    assert!(
        matches!(again, Err(BrokerError::UnknownOutcome(_))),
        "the retry answered {again:?}"
    );
    assert_eq!(
        fake.order_bodies(2106).len(),
        0,
        "the order frame reached the venue despite the failed write"
    );
    let adapter = broker.lock().expect("broker");
    assert!(
        adapter
            .orders("4242")
            .iter()
            .any(|row| row.idempotency_key == "key-write" && row.status == OrderStatus::Unknown),
        "the failed write did not keep an unknown row: {:?}",
        adapter.orders("4242")
    );
}

/// 57.1: our order is accepted, another order on the account fills, and our
/// fill arrives without the key. The accepted id is what tells them apart.
#[tokio::test]
async fn a_fill_without_the_key_is_matched_by_the_accepted_id() {
    let (_fake, url) = Fake::start(ACCESS).await;
    _fake.with_acceptance();
    _fake.with_stranger();
    let broker = adapter(&url, ACCESS, false).await;
    let ack = on_wire(&broker, |adapter| {
        adapter.place("4242", &order_intent(OrderType::Market, None), "key-s")
    })
    .await
    .expect("filled");
    assert_eq!(ack.order_id, "7100", "the stranger's fill was taken");
    assert_eq!(ack.filled_price, Some(1.1001));
    let mut adapter = broker.lock().expect("broker");
    let events = adapter.events();
    assert_eq!(events.len(), 1, "{events:?}");
    match &events[0] {
        BrokerEvent::Filled {
            order_id,
            position_id,
            price,
            ..
        } => {
            assert_eq!(order_id, "7100");
            assert_eq!(position_id.as_deref(), Some("9100"));
            assert_eq!(*price, 1.1001, "the stranger's price is not ours");
        }
        other => panic!("{other:?}"),
    }
    assert!(adapter.positions("4242").iter().all(|row| row.id != "9200"));
}

/// 72.1 reviewer: a lost answer to modify, cancel or close leaves that
/// operation unknown; a retry is refused until reconciliation rather than
/// sent again.
#[tokio::test]
async fn a_lost_modify_cancel_or_close_answer_is_unknown_and_not_retried() {
    let (fake, url) = Fake::start(ACCESS).await;
    let broker = adapter(&url, ACCESS, false).await;

    fake.drop_next_modify();
    let patch = OrderPatch {
        stop: Some(1.08),
        ..OrderPatch::default()
    };
    let (p1, p2) = (patch.clone(), patch);
    let first = on_wire(&broker, move |a| a.modify("4242", "9001", &p1)).await;
    assert!(
        matches!(first, Err(BrokerError::UnknownOutcome(_))),
        "{first:?}"
    );
    let again = on_wire(&broker, move |a| a.modify("4242", "9001", &p2)).await;
    assert!(
        matches!(again, Err(BrokerError::UnknownOutcome(_))),
        "{again:?}"
    );
    assert_eq!(
        fake.order_bodies(2110).len(),
        1,
        "modify was retried on the wire"
    );

    fake.drop_next_cancel();
    let first = on_wire(&broker, |a| a.cancel("4242", "7001")).await;
    assert!(
        matches!(first, Err(BrokerError::UnknownOutcome(_))),
        "{first:?}"
    );
    let again = on_wire(&broker, |a| a.cancel("4242", "7001")).await;
    assert!(
        matches!(again, Err(BrokerError::UnknownOutcome(_))),
        "{again:?}"
    );
    assert_eq!(
        fake.order_bodies(2108).len(),
        1,
        "cancel was retried on the wire"
    );

    fake.drop_next_close();
    let part = PartClose {
        position_id: "9001".to_owned(),
        lots: 0.2,
    };
    let (c1, c2) = (part.clone(), part);
    let first = on_wire(&broker, move |a| a.close("4242", &c1)).await;
    assert!(
        matches!(first, Err(BrokerError::UnknownOutcome(_))),
        "{first:?}"
    );
    let again = on_wire(&broker, move |a| a.close("4242", &c2)).await;
    assert!(
        matches!(again, Err(BrokerError::UnknownOutcome(_))),
        "{again:?}"
    );
    assert_eq!(
        fake.order_bodies(2111).len(),
        1,
        "close was retried on the wire"
    );
}

// ── 72.1: the trading routes serve the cTrader adapter over HTTP ──────────

fn cookie_value(response: &Response, name: &str) -> Option<String> {
    response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .find_map(|value| {
            let pair = value.split(';').next()?;
            let (key, value) = pair.split_once('=')?;
            (key == name && !value.is_empty()).then(|| value.to_owned())
        })
}

async fn unlock_trading(state: &AppState, session: &str) -> String {
    let set = call(
        state,
        request(
            Method::POST,
            "/api/trading/pin",
            Some(json!({ "pin": "123456" })),
            Some(session),
        ),
    )
    .await;
    assert_eq!(set.status(), StatusCode::OK, "{}", text(set).await);
    unlock_existing(state, session).await
}

async fn unlock_existing(state: &AppState, session: &str) -> String {
    let opened = call(
        state,
        request(
            Method::POST,
            "/api/trading/unlock",
            Some(json!({ "pin": "123456" })),
            Some(session),
        ),
    )
    .await;
    assert_eq!(opened.status(), StatusCode::OK, "{}", text(opened).await);
    cookie_value(&opened, "ocd_trading").expect("unlock cookie")
}

async fn create_trading(state: &AppState, session: &str, credential: Value, mode: &str) -> String {
    let mut payload = json!({
        "label": "Pepperstone",
        "platform": "ctrader",
        "mode": mode,
        "tradingEnabled": true,
        "credential": credential
    });
    if mode == "live" {
        payload["confirmLive"] = json!(true);
    }
    let response = call(
        state,
        request(Method::POST, "/api/accounts", Some(payload), Some(session)),
    )
    .await;
    let status = response.status();
    let body = text(response).await;
    let created: Value = serde_json::from_str(&body).expect("created account");
    assert_eq!(status, StatusCode::OK, "{body}");
    created["id"].as_str().expect("account id").to_owned()
}

fn trading_request(
    method: Method,
    uri: &str,
    body: Option<Value>,
    session: &str,
    unlock: &str,
    account: &str,
) -> Request<Body> {
    let mut req = request(method, uri, body, Some(session));
    req.headers_mut().append(
        header::COOKIE,
        format!("ocd_trading={unlock}").parse().expect("cookie"),
    );
    req.headers_mut()
        .insert("x-ocd-account", account.parse().expect("account header"));
    req
}

async fn trading_json(
    state: &AppState,
    method: Method,
    uri: &str,
    body: Option<Value>,
    session: &str,
    unlock: &str,
    account: &str,
) -> (StatusCode, Value) {
    let response = call(
        state,
        trading_request(method, uri, body, session, unlock, account),
    )
    .await;
    let status = response.status();
    let raw = text(response).await;
    (
        status,
        serde_json::from_str(&raw).unwrap_or(Value::String(raw)),
    )
}

fn trade_body(key: &str, symbol: &str, lots: f64) -> Value {
    json!({
        "idempotencyKey": key,
        "symbol": symbol,
        "side": "buy",
        "kind": "market",
        "lots": lots,
        "stop": 1.09,
        "take": 1.10
    })
}

/// Place an order whose answer is lost, optionally applying it at the venue.
async fn drop_into_unknown(
    fake: &Fake,
    state: &AppState,
    session: &str,
    unlock: &str,
    account: &str,
    key: &str,
    delivered: bool,
) {
    fake.drop_next_order();
    if delivered {
        fake.deliver_dropped();
    }
    let (status, body) = trading_json(
        state,
        Method::POST,
        "/api/trading/orders",
        Some(trade_body(key, "ctrader:EURUSD", 0.2)),
        session,
        unlock,
        account,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], json!("unknown_outcome"), "{body}");
}

/// Scan and return the open reconciliation id of one unknown order.
async fn unknown_difference_id(
    state: &AppState,
    session: &str,
    unlock: &str,
    account: &str,
    key: &str,
) -> String {
    assert!(ocd::reconcile::scan(state).await.expect("scan") >= 1);
    let (_, listed) = trading_json(
        state,
        Method::GET,
        "/api/trading/reconciliation",
        None,
        session,
        unlock,
        account,
    )
    .await;
    listed["differences"]
        .as_array()
        .expect("differences")
        .iter()
        .find(|row| row["kind"] == json!("unknown_order") && row["subject"] == json!(key))
        .unwrap_or_else(|| panic!("no unknown row for {key}: {listed}"))["id"]
        .as_str()
        .expect("id")
        .to_owned()
}

async fn assert_unknown_row_remains(
    state: &AppState,
    session: &str,
    unlock: &str,
    account: &str,
    key: &str,
) {
    let (_, orders) = trading_json(
        state,
        Method::GET,
        &format!("/api/trading/accounts/{account}/orders"),
        None,
        session,
        unlock,
        account,
    )
    .await;
    assert!(
        orders["orders"]
            .as_array()
            .expect("orders")
            .iter()
            .any(|row| row["idempotency_key"] == json!(key) && row["status"] == json!("unknown")),
        "the unknown row {key} was dropped: {orders}"
    );
}

#[tokio::test]
async fn a_ctrader_trade_route_places_modifies_closes_and_never_touches_paper() {
    let (fake, url) = Fake::start(ACCESS).await;
    let (state, _store) = state().await;
    state.set_ctrader_url(&url);
    let session = login(&state).await;
    let unlock = unlock_trading(&state, &session).await;
    let account = create_trading(&state, &session, credential(ACCESS), "demo").await;
    assert_ne!(account, "4242", "the route uses the stored account id");

    // Place.
    let (status, placed) = trading_json(
        &state,
        Method::POST,
        "/api/trading/orders",
        Some(trade_body("route-1", "ctrader:EURUSD", 0.5)),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{placed}");
    assert_eq!(placed["order"]["status"], json!("filled"));
    assert_eq!(placed["order"]["order_id"], json!("7100"));
    let sent = fake.order_bodies(2106);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["ctidTraderAccountId"], json!(4242));
    assert_eq!(sent[0]["volume"], json!(5_000_000));
    assert_eq!(sent[0]["clientOrderId"], json!("route-1"));

    // A cTrader account never reaches paper state.
    let paper_rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM paper_broker WHERE id = ?")
        .bind(&account)
        .fetch_one(&state.pool)
        .await
        .expect("paper rows");
    assert_eq!(paper_rows, 0, "a cTrader route wrote paper state");
    let store = ocd::broker::BrokerStore::new(state.pool.clone());
    assert!(state.paper().broker(&store, &account).await.is_err());

    // Reads come from the adapter: the seed position and the fill.
    let (status, positions) = trading_json(
        &state,
        Method::GET,
        &format!("/api/trading/accounts/{account}/positions"),
        None,
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{positions}");
    let rows = positions["positions"].as_array().expect("positions");
    assert!(
        rows.iter().any(|row| row["id"] == json!("9100")
            && row["symbol"] == json!("ctrader:EURUSD")
            && row["lots"] == json!(0.5)),
        "{positions}"
    );
    let (status, balance) = trading_json(
        &state,
        Method::GET,
        &format!("/api/trading/accounts/{account}/balance"),
        None,
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{balance}");
    assert_eq!(balance["balance"]["balance"], json!(1000.0), "{balance}");

    // Modify the opened position's stop.
    let (status, modified) = trading_json(
        &state,
        Method::PATCH,
        "/api/trading/orders/9100",
        Some(json!({ "stop": 1.08 })),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{modified}");
    let amend = fake.order_bodies(2110);
    assert_eq!(amend.last().expect("amend")["positionId"], json!(9100));
    assert_eq!(amend.last().expect("amend")["stopLoss"], json!(1.08));

    // Partial close, then close the remainder.
    let (status, partial) = trading_json(
        &state,
        Method::POST,
        "/api/trading/positions/9100/close",
        Some(json!({ "lots": 0.2 })),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{partial}");
    assert_eq!(partial["lots"], json!(0.2));
    assert_eq!(
        fake.order_bodies(2111).last().expect("close")["volume"],
        json!(2_000_000)
    );
    let (status, rest) = trading_json(
        &state,
        Method::GET,
        &format!("/api/trading/accounts/{account}/positions"),
        None,
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{rest}");
    let remaining = rest["positions"]
        .as_array()
        .expect("positions")
        .iter()
        .find(|row| row["id"] == json!("9100"))
        .expect("the rest of 9100");
    assert_eq!(remaining["lots"], json!(0.3));

    let (status, closed) = trading_json(
        &state,
        Method::POST,
        "/api/trading/positions/9100/close",
        Some(json!({ "lots": 0.3 })),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{closed}");
    assert_eq!(
        fake.order_bodies(2111).last().expect("full close")["volume"],
        json!(3_000_000)
    );
    let (status, after) = trading_json(
        &state,
        Method::GET,
        &format!("/api/trading/accounts/{account}/positions"),
        None,
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{after}");
    assert!(after["positions"]
        .as_array()
        .expect("positions")
        .iter()
        .all(|row| row["id"] != json!("9100")));

    // The fill and the closes joined the journal; every action is audited.
    let trade: (String, String) = sqlx::query_as(
        "SELECT symbol, status FROM trades WHERE account_id = ? AND external_ref = '9100'",
    )
    .bind(&account)
    .fetch_one(&state.pool)
    .await
    .expect("journal trade");
    assert_eq!(trade.0, "ctrader:EURUSD");
    assert_eq!(trade.1, "closed");
    let actions: Vec<String> =
        sqlx::query_scalar("SELECT action FROM audit WHERE account_id = ? ORDER BY id")
            .bind(&account)
            .fetch_all(&state.pool)
            .await
            .expect("audit");
    for action in [
        "account.create",
        "trade.place",
        "trade.modify",
        "trade.close",
    ] {
        assert!(
            actions.iter().any(|row| row == action),
            "{action} missing from {actions:?}"
        );
    }
}

#[tokio::test]
async fn a_ctrader_unprotected_fill_is_a_success_with_position_id_and_replays() {
    let (fake, url) = Fake::start_stateful(ACCESS, 0).await;
    fake.refuse_protection();
    let (state, _store) = state().await;
    state.set_ctrader_url(&url);
    let session = login(&state).await;
    let unlock = unlock_trading(&state, &session).await;
    let account = create_trading(&state, &session, credential(ACCESS), "demo").await;

    let (status, placed) = trading_json(
        &state,
        Method::POST,
        "/api/trading/orders",
        Some(trade_body("naked-1", "ctrader:EURUSD", 0.5)),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{placed}");
    assert_eq!(placed["order"]["status"], json!("filled"), "{placed}");
    assert_eq!(
        placed["order"]["warning"],
        json!("open without protection"),
        "{placed}"
    );
    assert_eq!(placed["order"]["position_id"], json!("9100"), "{placed}");
    let reason = placed["order"]["warning_reason"]
        .as_str()
        .unwrap_or_default();
    assert!(reason.contains("INVALID_STOP_LOSS"), "{placed}");

    // The book shows the real position, naked, ready to protect or close.
    let (status, positions) = trading_json(
        &state,
        Method::GET,
        &format!("/api/trading/accounts/{account}/positions"),
        None,
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{positions}");
    let opened = positions["positions"]
        .as_array()
        .expect("positions")
        .iter()
        .find(|row| row["id"] == json!("9100"))
        .unwrap_or_else(|| panic!("missing position 9100: {positions}"));
    assert_eq!(opened["stop"], Value::Null, "{positions}");
    assert_eq!(opened["take"], Value::Null, "{positions}");

    // A retry of the same key answers the same outcome without a second order.
    let (status, again) = trading_json(
        &state,
        Method::POST,
        "/api/trading/orders",
        Some(trade_body("naked-1", "ctrader:EURUSD", 0.5)),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["order"], placed["order"], "{again}");
    assert_eq!(
        fake.order_bodies(2106).len(),
        1,
        "the retry placed a second order"
    );
}

#[tokio::test]
async fn a_ctrader_rejection_answers_the_brokers_reason_and_emits_an_event() {
    let (fake, url) = Fake::start(ACCESS).await;
    fake.refuse_orders();
    let (state, _store) = state().await;
    state.set_ctrader_url(&url);
    let session = login(&state).await;
    let unlock = unlock_trading(&state, &session).await;
    let account = create_trading(&state, &session, credential(ACCESS), "demo").await;
    let mut events = state.subscribe();

    let (status, refused) = trading_json(
        &state,
        Method::POST,
        "/api/trading/orders",
        Some(trade_body("reject-1", "ctrader:EURUSD", 0.5)),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    let message = refused["error"]["message"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(message.contains("TRADING_DISABLED"), "{message}");
    assert!(message.contains("the market is closed"), "{message}");

    // The failure became a broker event, not a silent error.
    let mut seen = false;
    while let Ok(event) = events.try_recv() {
        if let ocd::ServerEvent::Trade {
            account: owner,
            event,
            ..
        } = event
        {
            if owner == account && event["type"] == json!("rejected") {
                seen = true;
                assert!(event["reason"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("TRADING_DISABLED"));
            }
        }
    }
    assert!(seen, "the rejection never reached the event stream");
    let paper_rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM paper_broker WHERE id = ?")
        .bind(&account)
        .fetch_one(&state.pool)
        .await
        .expect("paper rows");
    assert_eq!(paper_rows, 0);

    // 72.1 reviewer: the rejection is in the journal's durable broker events,
    // not only on the transient event stream.
    let recorded: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM broker_events WHERE account_id = ? AND kind = 'rejected'",
    )
    .bind(&account)
    .fetch_one(&state.pool)
    .await
    .expect("rejected events are persisted");
    assert!(recorded >= 1, "the rejection was not persisted");
}

#[tokio::test]
async fn a_disconnect_mid_order_is_unknown_and_does_not_reach_paper() {
    let (fake, url) = Fake::start(ACCESS).await;
    fake.drop_next_order();
    let (state, _store) = state().await;
    state.set_ctrader_url(&url);
    let session = login(&state).await;
    let unlock = unlock_trading(&state, &session).await;
    let account = create_trading(&state, &session, credential(ACCESS), "demo").await;

    let (status, lost) = trading_json(
        &state,
        Method::POST,
        "/api/trading/orders",
        Some(trade_body("drop-1", "ctrader:EURUSD", 0.5)),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{lost}");
    assert_eq!(lost["error"]["code"], json!("unknown_outcome"), "{lost}");
    assert_eq!(fake.order_bodies(2106).len(), 1);

    // Retrying the same key does not send a second order.
    let (status, again) = trading_json(
        &state,
        Method::POST,
        "/api/trading/orders",
        Some(trade_body("drop-1", "ctrader:EURUSD", 0.5)),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{again}");
    assert_eq!(again["error"]["code"], json!("unknown_outcome"));
    assert_eq!(fake.order_bodies(2106).len(), 1, "the adapter retried");
    let paper_rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM paper_broker WHERE id = ?")
        .bind(&account)
        .fetch_one(&state.pool)
        .await
        .expect("paper rows");
    assert_eq!(paper_rows, 0);
}

#[tokio::test]
async fn a_live_ctrader_account_never_reaches_the_wire_from_the_routes() {
    let (fake, url) = Fake::start(ACCESS).await;
    let (state, _store) = state().await;
    state.set_ctrader_url(&url);
    let session = login(&state).await;
    let unlock = unlock_trading(&state, &session).await;
    let mut live = credential(ACCESS);
    live["environment"] = json!("live");
    let account = create_trading(&state, &session, live, "live").await;

    let (status, refused) = trading_json(
        &state,
        Method::POST,
        "/api/trading/orders",
        Some(trade_body("live-1", "ctrader:EURUSD", 0.5)),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert!(
        status == StatusCode::FORBIDDEN || status == StatusCode::BAD_REQUEST,
        "{status} {refused}"
    );
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("57.7"),
        "{refused}"
    );
    assert!(
        fake.order_bodies(2106).is_empty(),
        "a live order reached the wire"
    );
}

#[tokio::test]
async fn ctrader_events_reach_the_journal_and_reconciliation() {
    let (fake, url) = Fake::start(ACCESS).await;
    let (state, _store) = state().await;
    state.set_ctrader_url(&url);
    let session = login(&state).await;
    let unlock = unlock_trading(&state, &session).await;
    let account = create_trading(&state, &session, credential(ACCESS), "demo").await;

    // The fill opens a journal trade valued with the adapter's own symbol spec.
    let (status, placed) = trading_json(
        &state,
        Method::POST,
        "/api/trading/orders",
        Some(trade_body("journal-1", "ctrader:EURUSD", 0.25)),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{placed}");
    let trade: (String, String) = sqlx::query_as(
        "SELECT symbol, status FROM trades WHERE account_id = ? AND external_ref = '9100'",
    )
    .bind(&account)
    .fetch_one(&state.pool)
    .await
    .expect("journal trade");
    assert_eq!(trade.0, "ctrader:EURUSD");
    assert_eq!(trade.1, "open");

    // The scan sees the adapter's snapshot: the seed position the ledger lost
    // and the old seed order.
    assert_eq!(ocd::reconcile::scan(&state).await.expect("scan"), 2);
    let (status, listed) = trading_json(
        &state,
        Method::GET,
        "/api/trading/reconciliation",
        None,
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let differences = listed["differences"].as_array().expect("differences");
    let position = differences
        .iter()
        .find(|row| row["kind"] == json!("position_not_in_ledger"))
        .expect("the venue's seed position is listed");
    assert_eq!(position["subject"], json!("9001"));
    assert_eq!(position["symbol"], json!("ctrader:EURUSD"));
    let position_id = position["id"].as_str().expect("difference id").to_owned();
    let stuck = differences
        .iter()
        .find(|row| row["kind"] == json!("stuck_order"))
        .expect("the old seed order is listed");
    assert_eq!(stuck["subject"], json!("7001"));
    let stuck_id = stuck["id"].as_str().expect("difference id").to_owned();

    // Adopt the venue's position: the journal gets one trade, no paper state.
    let (status, adopted) = trading_json(
        &state,
        Method::POST,
        &format!("/api/trading/reconciliation/{position_id}"),
        Some(json!({ "choice": "adopt" })),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{adopted}");
    let adopted_trade: (String,) =
        sqlx::query_as("SELECT symbol FROM trades WHERE account_id = ? AND external_ref = '9001'")
            .bind(&account)
            .fetch_one(&state.pool)
            .await
            .expect("adopted trade");
    assert_eq!(adopted_trade.0, "ctrader:EURUSD");
    let paper_rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM paper_broker WHERE id = ?")
        .bind(&account)
        .fetch_one(&state.pool)
        .await
        .expect("paper rows");
    assert_eq!(paper_rows, 0);

    // Cancel the stuck seed order through the adapter.
    let (status, cancelled) = trading_json(
        &state,
        Method::POST,
        &format!("/api/trading/reconciliation/{stuck_id}"),
        Some(json!({ "choice": "cancel" })),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{cancelled}");
    assert_eq!(
        fake.order_bodies(2108).last().expect("cancel")["orderId"],
        json!(7001)
    );
    assert_eq!(ocd::reconcile::scan(&state).await.expect("scan"), 0);
}

#[tokio::test]
async fn a_ctrader_route_needs_the_unlock_even_with_a_bearer_token() {
    let (fake, url) = Fake::start(ACCESS).await;
    let (state, _store) = state().await;
    state.set_ctrader_url(&url);
    let session = login(&state).await;
    let unlock = unlock_trading(&state, &session).await;
    let account = create_trading(&state, &session, credential(ACCESS), "demo").await;

    let mut create = request(
        Method::POST,
        "/api/api-tokens",
        Some(json!({
            "label": "bot",
            "scopes": ["trade"],
            "maxLots": 1.0,
            "symbols": ["EURUSD"]
        })),
        Some(&session),
    );
    create.headers_mut().append(
        header::COOKIE,
        format!("ocd_trading={unlock}").parse().expect("cookie"),
    );
    let response = call(&state, create).await;
    let status = response.status();
    let raw = text(response).await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    let body: Value = serde_json::from_str(&raw).expect("token body");
    let token = body["token"].as_str().expect("token").to_owned();
    let token_id = body["tokenInfo"]["id"]
        .as_str()
        .expect("token id")
        .to_owned();
    sqlx::query(
        "INSERT INTO agent_modes (token_id, account_id, mode, symbols, created_at, updated_at) \
         VALUES (?, ?, 'auto', '[]', 0, 0)",
    )
    .bind(&token_id)
    .bind(&account)
    .execute(&state.pool)
    .await
    .expect("mode row");

    // Bearer without the unlock cookie is refused on a real account.
    let mut no_unlock = request(
        Method::PATCH,
        "/api/trading/orders/9001",
        Some(json!({ "stop": 1.08 })),
        None,
    );
    no_unlock.headers_mut().insert(
        header::AUTHORIZATION,
        format!("Bearer {token}").parse().expect("auth"),
    );
    no_unlock
        .headers_mut()
        .insert("x-ocd-account", account.parse().expect("account"));
    let response = call(&state, no_unlock).await;
    let status = response.status();
    let body: Value = serde_json::from_str(&text(response).await).expect("error body");
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], json!("locked"), "{body}");
    assert!(fake.order_bodies(2110).is_empty());

    // With the owner's unlock cookie the same bearer modify reaches the wire.
    let mut with_unlock = request(
        Method::PATCH,
        "/api/trading/orders/9001",
        Some(json!({ "stop": 1.08 })),
        None,
    );
    with_unlock.headers_mut().insert(
        header::AUTHORIZATION,
        format!("Bearer {token}").parse().expect("auth"),
    );
    with_unlock.headers_mut().append(
        header::COOKIE,
        format!("ocd_trading={unlock}").parse().expect("cookie"),
    );
    with_unlock
        .headers_mut()
        .insert("x-ocd-account", account.parse().expect("account"));
    let response = call(&state, with_unlock).await;
    let status = response.status();
    let body = text(response).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let amend = fake.order_bodies(2110);
    assert_eq!(amend.len(), 1);
    assert_eq!(amend[0]["positionId"], json!(9001));
    assert_eq!(amend[0]["stopLoss"], json!(1.08));
}

// ── 72.2: the shared 36.1 contract suite and unknown outcomes ─────────────

#[tokio::test]
async fn the_shared_contract_suite_runs_against_ctrader_hedging_and_netting() {
    for account_type in [0_i64, 1] {
        let (fake, url) = Fake::start_stateful(ACCESS, account_type).await;
        let broker = adapter(&url, ACCESS, false).await;
        {
            let adapter = broker.lock().expect("broker");
            let expected = if account_type == 0 {
                oc_core::broker::AccountingMode::Hedging
            } else {
                oc_core::broker::AccountingMode::Netting
            };
            assert_eq!(adapter.capabilities().mode, expected);
        }
        let arming = fake.clone();
        tokio::task::spawn_blocking(move || {
            let mut guard = broker.lock().expect("broker");
            let mut armed = 0;
            broker_contract::exercise(
                &mut *guard,
                "ctrader:EURUSD",
                true,
                move |_| {
                    armed += 1;
                    arming.drop_next_order();
                    if armed == 2 {
                        arming.deliver_dropped();
                    }
                },
                |adapter| adapter.simulate_disconnect("socket closed"),
            );
        })
        .await
        .expect("the shared contract suite passed");
    }
}

#[tokio::test]
async fn an_unknown_order_blocks_a_new_order_until_it_is_closed_as_not_delivered() {
    let (fake, url) = Fake::start_stateful(ACCESS, 1).await;
    let (state, _store) = state().await;
    state.set_ctrader_url(&url);
    let session = login(&state).await;
    let unlock = unlock_trading(&state, &session).await;
    let account = create_trading(&state, &session, credential(ACCESS), "demo").await;

    // The order goes out, the answer never arrives, and the venue did not
    // apply it: it is unknown, not accepted and not rejected.
    fake.drop_next_order();
    let (status, body) = trading_json(
        &state,
        Method::POST,
        "/api/trading/orders",
        Some(trade_body("unknown-1", "ctrader:EURUSD", 0.2)),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], json!("unknown_outcome"), "{body}");

    let (status, orders) = trading_json(
        &state,
        Method::GET,
        &format!("/api/trading/accounts/{account}/orders"),
        None,
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{orders}");
    assert!(
        orders["orders"]
            .as_array()
            .expect("orders")
            .iter()
            .any(|row| {
                row["idempotency_key"] == json!("unknown-1")
                    && row["status"] == json!("unknown")
                    && row["symbol"] == json!("ctrader:EURUSD")
            }),
        "the unknown order is named in the order list: {orders}"
    );
    let (status, positions) = trading_json(
        &state,
        Method::GET,
        &format!("/api/trading/accounts/{account}/positions"),
        None,
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{positions}");
    assert!(positions["positions"]
        .as_array()
        .expect("positions")
        .is_empty());
    let rejected_events: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM broker_events WHERE account_id = ? AND kind IN ('rejected', 'filled')",
    )
    .bind(&account)
    .fetch_one(&state.pool)
    .await
    .expect("broker events");
    assert_eq!(
        rejected_events, 0,
        "an unknown outcome is neither accepted nor rejected"
    );

    // The same key is not sent again; another intent on it is a mismatch.
    let (status, body) = trading_json(
        &state,
        Method::POST,
        "/api/trading/orders",
        Some(trade_body("unknown-1", "ctrader:EURUSD", 0.2)),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], json!("unknown_outcome"), "{body}");
    let (status, body) = trading_json(
        &state,
        Method::POST,
        "/api/trading/orders",
        Some(trade_body("unknown-1", "ctrader:EURUSD", 0.4)),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body["error"]["code"],
        json!("idempotency_mismatch"),
        "{body}"
    );
    assert_eq!(
        fake.order_bodies(2106).len(),
        1,
        "the key was retried on the wire"
    );

    // A new order on the same symbol needs an explicit confirmation while the
    // unknown order is unresolved.
    let (status, body) = trading_json(
        &state,
        Method::POST,
        "/api/trading/orders",
        Some(trade_body("next-1", "ctrader:EURUSD", 0.1)),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body["error"]["code"],
        json!("unknown_order_pending"),
        "{body}"
    );
    assert_eq!(
        fake.order_bodies(2106).len(),
        1,
        "the blocked order reached the wire"
    );
    let mut confirmed = trade_body("next-1", "ctrader:EURUSD", 0.1);
    confirmed["confirmUnknown"] = json!(true);
    let (status, body) = trading_json(
        &state,
        Method::POST,
        "/api/trading/orders",
        Some(confirmed),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(fake.order_bodies(2106).len(), 2);

    // Reconciliation lists the unknown order by its client order id and
    // closes the question as "not delivered", releasing the key and symbol.
    let open = ocd::reconcile::scan(&state).await.expect("scan");
    assert!(open >= 1, "the unknown order is a difference");
    let (status, listed) = trading_json(
        &state,
        Method::GET,
        "/api/trading/reconciliation",
        None,
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let row = listed["differences"]
        .as_array()
        .expect("differences")
        .iter()
        .find(|row| row["kind"] == json!("unknown_order"))
        .unwrap_or_else(|| panic!("no unknown_order difference: {listed}"))
        .clone();
    assert_eq!(row["subject"], json!("unknown-1"), "{row}");
    assert_eq!(row["symbol"], json!("ctrader:EURUSD"), "{row}");
    let id = row["id"].as_str().expect("id").to_owned();
    let (status, resolved) = trading_json(
        &state,
        Method::POST,
        &format!("/api/trading/reconciliation/{id}"),
        Some(json!({ "choice": "not_delivered" })),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{resolved}");

    let (status, orders) = trading_json(
        &state,
        Method::GET,
        &format!("/api/trading/accounts/{account}/orders"),
        None,
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{orders}");
    assert!(orders["orders"]
        .as_array()
        .expect("orders")
        .iter()
        .all(
            |row| row["idempotency_key"] != json!("unknown-1") || row["status"] != json!("unknown")
        ));

    // Without the confirmation, the same symbol is open for new orders again.
    let (status, body) = trading_json(
        &state,
        Method::POST,
        "/api/trading/orders",
        Some(trade_body("after-1", "ctrader:EURUSD", 0.1)),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn reconciliation_adopts_an_unknown_order_the_venue_actually_holds() {
    let (fake, url) = Fake::start_stateful(ACCESS, 1).await;
    let (state, _store) = state().await;
    state.set_ctrader_url(&url);
    let session = login(&state).await;
    let unlock = unlock_trading(&state, &session).await;
    let account = create_trading(&state, &session, credential(ACCESS), "demo").await;

    // The order reached the venue and filled; its answer was lost on the way
    // back. Until reconciliation the trader does not know it exists.
    fake.drop_next_order();
    fake.deliver_dropped();
    let (status, body) = trading_json(
        &state,
        Method::POST,
        "/api/trading/orders",
        Some(trade_body("unknown-adopt", "ctrader:EURUSD", 0.2)),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], json!("unknown_outcome"), "{body}");

    ocd::reconcile::scan(&state).await.expect("scan");
    let (status, listed) = trading_json(
        &state,
        Method::GET,
        "/api/trading/reconciliation",
        None,
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let id = listed["differences"]
        .as_array()
        .expect("differences")
        .iter()
        .find(|row| {
            row["kind"] == json!("unknown_order") && row["subject"] == json!("unknown-adopt")
        })
        .unwrap_or_else(|| panic!("no unknown_order difference: {listed}"))["id"]
        .as_str()
        .expect("id")
        .to_owned();

    // Closing it as not delivered would be a lie while the venue holds it.
    let (status, refused) = trading_json(
        &state,
        Method::POST,
        &format!("/api/trading/reconciliation/{id}"),
        Some(json!({ "choice": "not_delivered" })),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");

    let (status, adopted) = trading_json(
        &state,
        Method::POST,
        &format!("/api/trading/reconciliation/{id}"),
        Some(json!({ "choice": "adopt" })),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{adopted}");

    let (status, positions) = trading_json(
        &state,
        Method::GET,
        &format!("/api/trading/accounts/{account}/positions"),
        None,
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{positions}");
    let rows = positions["positions"].as_array().expect("positions");
    assert_eq!(rows.len(), 1, "{positions}");
    assert_eq!(rows[0]["symbol"], json!("ctrader:EURUSD"), "{positions}");
    assert_eq!(rows[0]["lots"], json!(0.2), "{positions}");

    let (status, orders) = trading_json(
        &state,
        Method::GET,
        &format!("/api/trading/accounts/{account}/orders"),
        None,
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{orders}");
    assert!(
        orders["orders"]
            .as_array()
            .expect("orders")
            .iter()
            .all(|row| row["status"] != json!("unknown")),
        "{orders}"
    );
}

/// 70.24 (6) / 72.2 reviewer: a lost protection amend after the venue accepted
/// the order does not turn a known fill into an error or an unknown order; the
/// response names it "open without protection" with the position id, the
/// position is naked, the key is remembered, and a retry replays the ack.
#[tokio::test]
async fn a_lost_protection_amend_keeps_the_order_known_and_retries_without_a_duplicate() {
    let (fake, url) = Fake::start_stateful(ACCESS, 0).await;
    fake.drop_next_modify();
    let broker = adapter(&url, ACCESS, false).await;
    let intent = order_intent(OrderType::Market, None);
    let ack = {
        let intent = intent.clone();
        on_wire(&broker, move |adapter| {
            adapter.place("4242", &intent, "key-lost-protect")
        })
        .await
    }
    .expect("a lost protection amend is not an order failure");
    assert_eq!(ack.status, OrderStatus::Filled);
    let json = serde_json::to_value(&ack).expect("ack json");
    assert_eq!(json["warning"], json!("open without protection"), "{json}");
    assert_eq!(json["position_id"], json!("9100"), "{json}");
    let reason = json["warning_reason"].as_str().unwrap_or_default();
    assert!(reason.to_lowercase().contains("protect"), "{reason}");
    assert_eq!(fake.order_bodies(2106).len(), 1, "the order was sent once");
    assert_eq!(
        fake.order_bodies(2110).len(),
        1,
        "the amend was attempted once"
    );
    {
        let adapter = broker.lock().expect("broker");
        let position = adapter
            .positions("4242")
            .into_iter()
            .find(|row| row.id == "9100")
            .expect("the fill position");
        assert_eq!(position.stop, None, "the book claims a stop it never got");
        assert_eq!(position.take, None);
        assert!(
            adapter
                .orders("4242")
                .iter()
                .all(|row| row.idempotency_key != "key-lost-protect"
                    || row.status != OrderStatus::Unknown),
            "a known order is not listed as unknown"
        );
    }
    let again = {
        let intent = intent.clone();
        on_wire(&broker, move |adapter| {
            adapter.place("4242", &intent, "key-lost-protect")
        })
        .await
    }
    .expect("the known key replays its ack");
    assert_eq!(again.status, OrderStatus::Filled);
    let again_json = serde_json::to_value(&again).expect("ack json");
    assert_eq!(
        again_json["warning"],
        json!("open without protection"),
        "the replay lost the warning"
    );
    assert_eq!(
        again_json["position_id"],
        json!("9100"),
        "the replay lost the position id"
    );
    assert_eq!(
        fake.order_bodies(2106).len(),
        1,
        "a retry placed a second order"
    );
    assert_eq!(
        fake.order_bodies(2110).len(),
        1,
        "a retry amended protection again"
    );
}

/// 70.24 (6) reviewer: if the protection amend cannot be sent after the fill,
/// the order is still a success named "open without protection" with the
/// position id and a replay, not an order error that forgets the key.
#[tokio::test]
async fn a_protection_send_failure_after_fill_is_open_without_protection_and_replays() {
    let (fake, url) = Fake::start_stateful(ACCESS, 0).await;
    fake.close_after_fill();
    let broker = adapter(&url, ACCESS, false).await;
    let intent = order_intent(OrderType::Market, None);
    let ack = {
        let intent = intent.clone();
        on_wire(&broker, move |adapter| {
            adapter.place("4242", &intent, "key-send-fail-protect")
        })
        .await
    }
    .expect("a failed protection send is not an order failure");
    assert_eq!(ack.status, OrderStatus::Filled);
    let json = serde_json::to_value(&ack).expect("ack json");
    assert_eq!(json["warning"], json!("open without protection"), "{json}");
    assert_eq!(json["position_id"], json!("9100"), "{json}");
    let again = {
        let intent = intent.clone();
        on_wire(&broker, move |adapter| {
            adapter.place("4242", &intent, "key-send-fail-protect")
        })
        .await
    }
    .expect("the known key replays its ack");
    assert_eq!(again.status, OrderStatus::Filled);
    let again_json = serde_json::to_value(&again).expect("ack json");
    assert_eq!(
        again_json["warning"],
        json!("open without protection"),
        "the replay lost the warning"
    );
    assert_eq!(
        again_json["position_id"],
        json!("9100"),
        "the replay lost the position id"
    );
    assert_eq!(
        fake.order_bodies(2106).len(),
        1,
        "a retry placed a second order"
    );
}

/// 72.2 reviewer: the reconciliation scan refreshes a venue adapter before
/// comparing, so a position added at the venue appears on the next scan.
#[tokio::test]
async fn reconciliation_refreshes_a_venue_adapter_before_comparing() {
    let (fake, url) = Fake::start_stateful(ACCESS, 1).await;
    let (state, _store) = state().await;
    state.set_ctrader_url(&url);
    let session = login(&state).await;
    let unlock = unlock_trading(&state, &session).await;
    let account = create_trading(&state, &session, credential(ACCESS), "demo").await;
    // Open the adapter with an empty venue book.
    let (status, _) = trading_json(
        &state,
        Method::GET,
        &format!("/api/trading/accounts/{account}/orders"),
        None,
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    // The venue gains a position behind the adapter's back.
    fake.book
        .lock()
        .expect("book")
        .positions
        .push(BookPosition {
            id: 9300,
            symbol_id: 1,
            side: 1,
            volume: 2500000,
            price: 1.1,
            stop: None,
            take: None,
            opened_ms: 1_700_000_000_000,
            client_order_id: Some("manual-9300".to_owned()),
        });
    assert_eq!(ocd::reconcile::scan(&state).await.expect("scan"), 1);
    let (_, listed) = trading_json(
        &state,
        Method::GET,
        "/api/trading/reconciliation",
        None,
        &session,
        &unlock,
        &account,
    )
    .await;
    let differences = listed["differences"].as_array().expect("differences");
    assert!(
        differences
            .iter()
            .any(|row| row["kind"] == json!("position_not_in_ledger")
                && row["subject"] == json!("9300")),
        "the refreshed position is listed: {listed}"
    );
}

/// 72.2 reviewer: a failed venue refresh skips that account and keeps its
/// unresolved unknown orders instead of deleting their rows.
#[tokio::test]
async fn a_failed_refresh_keeps_unresolved_unknown_rows() {
    let (fake, url) = Fake::start_stateful(ACCESS, 1).await;
    let (state, _store) = state().await;
    state.set_ctrader_url(&url);
    let session = login(&state).await;
    let unlock = unlock_trading(&state, &session).await;
    let account = create_trading(&state, &session, credential(ACCESS), "demo").await;
    fake.drop_next_order();
    let (status, body) = trading_json(
        &state,
        Method::POST,
        "/api/trading/orders",
        Some(trade_body("unknown-sync-fail", "ctrader:EURUSD", 0.2)),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], json!("unknown_outcome"), "{body}");
    assert!(ocd::reconcile::scan(&state).await.expect("scan") >= 1);
    fake.fail_reconcile();
    let _ = ocd::reconcile::scan(&state).await.expect("scan failed");
    let (_, listed) = trading_json(
        &state,
        Method::GET,
        "/api/trading/reconciliation",
        None,
        &session,
        &unlock,
        &account,
    )
    .await;
    assert!(
        listed["differences"]
            .as_array()
            .expect("differences")
            .iter()
            .any(|row| row["kind"] == json!("unknown_order")
                && row["subject"] == json!("unknown-sync-fail")),
        "a failed refresh deleted the unknown row: {listed}"
    );
}

/// 70.24 (5): an order that filled and closed before reconciliation is still
/// found in the deal history, so it is never closed as not delivered.
#[tokio::test]
async fn an_unknown_order_closed_before_the_scan_is_found_in_deal_history() {
    let (fake, url) = Fake::start_stateful(ACCESS, 0).await;
    let (state, _store) = state().await;
    state.set_ctrader_url(&url);
    let session = login(&state).await;
    let unlock = unlock_trading(&state, &session).await;
    let account = create_trading(&state, &session, credential(ACCESS), "demo").await;

    fake.drop_next_order();
    fake.deliver_dropped();
    let (status, body) = trading_json(
        &state,
        Method::POST,
        "/api/trading/orders",
        Some(trade_body("unknown-closed", "ctrader:EURUSD", 0.2)),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], json!("unknown_outcome"), "{body}");
    assert_eq!(
        fake.order_bodies(2106)[0].get("label"),
        Some(&json!("unknown-closed")),
        "the venue can only return the key in a deal if the order carried it"
    );

    // The venue closes the position before the next reconciliation scan. A
    // rejected deal with the same label comes first in history: matching must
    // read all deals, not the first one, and the closing deal is linked by
    // position id because it carries no opening label.
    {
        let mut book = fake.book.lock().expect("book");
        let index = book
            .positions
            .iter()
            .position(|row| row.client_order_id.as_deref() == Some("unknown-closed"))
            .expect("the delivered position");
        let position = book.positions.remove(index);
        let at = now_ms();
        let rejected = json!({
            "dealId": 9900,
            "orderId": 8800,
            "symbolId": position.symbol_id,
            "tradeSide": position.side,
            "volume": position.volume,
            "filledVolume": 0,
            "executionPrice": 1.10,
            "positionId": position.id,
            "executionTimestamp": at.saturating_sub(1000),
            "dealStatus": 4,
            "label": "unknown-closed"
        });
        book.deals.insert(0, rejected);
        book.deals.push(json!({
            "dealId": 9901,
            "orderId": 8801,
            "symbolId": position.symbol_id,
            "tradeSide": if position.side == 1 { 2 } else { 1 },
            "volume": position.volume,
            "filledVolume": position.volume,
            "executionPrice": 1.11,
            "positionId": position.id,
            "executionTimestamp": at,
            "dealStatus": 2,
            "closePositionDetail": {
                "entryPrice": position.price,
                "grossProfit": 290,
                "swap": 0,
                "commission": -200,
                "balance": 100000,
                "moneyDigits": 2
            }
        }));
    }
    assert!(ocd::reconcile::scan(&state).await.expect("scan") >= 1);
    let (_, listed) = trading_json(
        &state,
        Method::GET,
        "/api/trading/reconciliation",
        None,
        &session,
        &unlock,
        &account,
    )
    .await;
    let id = listed["differences"]
        .as_array()
        .expect("differences")
        .iter()
        .find(|row| {
            row["kind"] == json!("unknown_order") && row["subject"] == json!("unknown-closed")
        })
        .unwrap_or_else(|| panic!("no unknown row: {listed}"))["id"]
        .as_str()
        .expect("id")
        .to_owned();

    let (status, refused) = trading_json(
        &state,
        Method::POST,
        &format!("/api/trading/reconciliation/{id}"),
        Some(json!({ "choice": "not_delivered" })),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert!(
        refused.to_string().to_lowercase().contains("adopt"),
        "{refused}"
    );
    let (_, orders) = trading_json(
        &state,
        Method::GET,
        &format!("/api/trading/accounts/{account}/orders"),
        None,
        &session,
        &unlock,
        &account,
    )
    .await;
    assert!(
        orders["orders"]
            .as_array()
            .expect("orders")
            .iter()
            .any(|row| {
                row["idempotency_key"] == json!("unknown-closed")
                    && row["status"] == json!("unknown")
            }),
        "a refused not-delivered still dropped the unknown row: {orders}"
    );

    let (status, adopted) = trading_json(
        &state,
        Method::POST,
        &format!("/api/trading/reconciliation/{id}"),
        Some(json!({ "choice": "adopt" })),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{adopted}");
    let (_, orders) = trading_json(
        &state,
        Method::GET,
        &format!("/api/trading/accounts/{account}/orders"),
        None,
        &session,
        &unlock,
        &account,
    )
    .await;
    assert!(
        orders["orders"]
            .as_array()
            .expect("orders")
            .iter()
            .all(|row| {
                !(row["idempotency_key"] == json!("unknown-closed")
                    && row["status"] == json!("unknown"))
            }),
        "{orders}"
    );
    let (_, positions) = trading_json(
        &state,
        Method::GET,
        &format!("/api/trading/accounts/{account}/positions"),
        None,
        &session,
        &unlock,
        &account,
    )
    .await;
    assert!(
        positions["positions"]
            .as_array()
            .expect("positions")
            .is_empty(),
        "a closed fill must not become an open position: {positions}"
    );

    // The adopted order is a filled order with a known fill price; its ack is
    // persisted and a retry replays it instead of sending a second order.
    let (_, orders) = trading_json(
        &state,
        Method::GET,
        &format!("/api/trading/accounts/{account}/orders"),
        None,
        &session,
        &unlock,
        &account,
    )
    .await;
    let order = orders["orders"]
        .as_array()
        .expect("orders")
        .iter()
        .find(|row| row["idempotency_key"] == json!("unknown-closed"))
        .unwrap_or_else(|| panic!("the adopted order row is missing: {orders}"));
    assert_eq!(order["status"], json!("filled"), "{order}");
    let (stored_state, ack_json): (String, Option<String>) = sqlx::query_as(
        "SELECT state, ack_json FROM broker_unknown_orders \
         WHERE account_id = ? AND client_order_id = 'unknown-closed'",
    )
    .bind(&account)
    .fetch_one(&state.pool)
    .await
    .expect("persisted ack");
    assert_eq!(stored_state, "seen");
    let ack: Value =
        serde_json::from_str(ack_json.as_deref().expect("ack json")).expect("ack parses");
    assert_eq!(ack["status"], json!("filled"), "{ack}");
    assert_eq!(ack["order_id"], json!("7100"), "{ack}");
    assert!(
        (ack["filled_price"].as_f64().expect("filled price") - 1.1001).abs() < 1e-9,
        "{ack}"
    );
    let sent = fake.order_bodies(2106).len();
    let (status, replayed) = trading_json(
        &state,
        Method::POST,
        "/api/trading/orders",
        Some(trade_body("unknown-closed", "ctrader:EURUSD", 0.2)),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{replayed}");
    assert_eq!(replayed["order"]["status"], json!("filled"), "{replayed}");
    assert_eq!(replayed["order"]["order_id"], json!("7100"), "{replayed}");
    assert!(
        (replayed["order"]["filled_price"]
            .as_f64()
            .expect("filled price")
            - 1.1001)
            .abs()
            < 1e-9,
        "{replayed}"
    );
    assert_eq!(
        fake.order_bodies(2106).len(),
        sent,
        "a retry of the adopted closed fill placed a second order"
    );

    // The closed fill joins the journal: an entry fill and an exit fill with
    // the deals' own commission, swap and gross.
    let trade: (String, f64, f64, f64, f64, i64) = sqlx::query_as(
        "SELECT status, commission, swap, gross, net, costs_unknown FROM trades \
         WHERE account_id = ? AND external_ref = '9100'",
    )
    .bind(&account)
    .fetch_one(&state.pool)
    .await
    .expect("journal trade");
    assert_eq!(trade.0, "closed", "a closed fill must close its trade");
    assert!((trade.1 + 5.5).abs() < 1e-6, "commission {}", trade.1);
    assert!(trade.2.abs() < 1e-6, "swap {}", trade.2);
    assert!((trade.3 - 2.9).abs() < 1e-6, "gross {}", trade.3);
    assert!((trade.4 + 2.6).abs() < 1e-6, "net {}", trade.4);
    assert_eq!(trade.5, 0, "the deals stated both costs");
    let fills: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM trade_fills WHERE trade_id = \
         (SELECT id FROM trades WHERE account_id = ? AND external_ref = '9100')",
    )
    .bind(&account)
    .fetch_one(&state.pool)
    .await
    .expect("fills");
    assert_eq!(
        fills, 2,
        "the entry and the exit fills must both be journaled"
    );
}

/// 70.26 (2): an old unknown order in an account with more than a page of
/// deals resolves through the venue's paged deal history, starting just before
/// the stored creation time rather than from the whole history.
#[tokio::test]
async fn an_old_unknown_order_resolves_through_a_paged_deal_history() {
    let (fake, url) = Fake::start_stateful(ACCESS, 0).await;
    let (state, _store) = state().await;
    let key = "unknown-old-paged";
    let created_at = 1_650_000_000i64;
    let base = created_at * 1000;
    let intent = order_intent(OrderType::Market, None);
    let intent_json = serde_json::to_string(&intent).expect("intent");
    sqlx::query(
        "INSERT INTO broker_unknown_orders \
           (account_id, client_order_id, state, intent_json, ack_json, created_at) \
         VALUES ('old-account', ?, 'unknown', ?, NULL, ?)",
    )
    .bind(key)
    .bind(&intent_json)
    .bind(created_at)
    .execute(&state.pool)
    .await
    .expect("seed unknown order");
    {
        let mut book = fake.book.lock().expect("book");
        for index in 0..1005i64 {
            book.deals.push(json!({
                "dealId": 10_000 + index,
                "orderId": 20_000 + index,
                "symbolId": 1,
                "tradeSide": 2,
                "volume": 10_000,
                "filledVolume": 10_000,
                "executionPrice": 1.1,
                "positionId": 40_000 + index,
                "executionTimestamp": base + 1 + index,
                "dealStatus": 2
            }));
        }
        book.deals.push(json!({
            "dealId": 99_000,
            "orderId": 88_000,
            "symbolId": 1,
            "tradeSide": 1,
            "volume": 5_000_000,
            "filledVolume": 5_000_000,
            "executionPrice": 1.1001,
            "positionId": 9399,
            "executionTimestamp": base + 5000,
            "dealStatus": 2,
            "label": key
        }));
    }
    let credentials =
        ocd::ctrader::Credentials::from_fields(credential(ACCESS).as_object().expect("object"))
            .expect("parses");
    let broker = CtraderBroker::open(
        &url,
        &credentials,
        "ctrader:",
        &ocd::net::Route::direct(),
        None,
        Some(UnknownStore::new(state.pool.clone(), "old-account")),
    )
    .await
    .expect("the order session opens");
    let broker = Arc::new(Mutex::new(broker));
    let result = on_wire(&broker, |adapter| {
        adapter.resolve_unknown("4242", key, UnknownResolution::Adopted)
    })
    .await;
    assert!(
        result.is_ok(),
        "an old unknown order with a paged history did not resolve: {result:?}"
    );
    let requests = fake.deal_requests();
    assert!(requests.len() >= 2, "history was not paged: {requests:?}");
    let first_from = requests[0]["fromTimestamp"].as_i64().expect("from");
    assert!(
        first_from < base,
        "the history did not start before the order: {requests:?}"
    );
    assert!(
        base - first_from <= 3_600_000,
        "the ask did not use a margin before the order: {requests:?}"
    );
    assert!(
        requests[0]["toTimestamp"].as_i64().expect("to") > base + 5000,
        "the ask did not reach the deal: {requests:?}"
    );
    assert!(
        requests
            .iter()
            .skip(1)
            .all(|request| request["fromTimestamp"].as_i64().expect("from") > first_from),
        "the paging cursor did not advance: {requests:?}"
    );
}

/// 70.26 (1 reviewer): a stop order's trigger is `stopPrice`, not `limitPrice`;
/// after the snapshot is rebuilt the amend must still send the stop price.
#[tokio::test]
async fn an_amend_of_a_stop_order_after_a_refresh_keeps_its_trigger_price() {
    let (fake, url) = Fake::start_stateful(ACCESS, 0).await;
    {
        let mut book = fake.book.lock().expect("book");
        book.orders.push(BookOrder {
            id: 7002,
            symbol_id: 1,
            side: 1,
            order_type: 3,
            volume: 1_000_000,
            price: Some(1.21),
            stop: None,
            take: Some(1.19),
            status: 1,
            created_ms: 1_700_000_000_000,
            client_order_id: "seed-stop".to_owned(),
        });
    }
    let broker = adapter(&url, ACCESS, false).await;
    // Refresh from the venue so the snapshot comes from snapshot_of.
    on_wire(&broker, |adapter| adapter.sync("4242"))
        .await
        .expect("sync");
    on_wire(&broker, |adapter| {
        adapter.modify(
            "4242",
            "7002",
            &OrderPatch {
                take: Some(1.15),
                ..OrderPatch::default()
            },
        )
    })
    .await
    .expect("move the stop order's take");
    let body = fake.order_bodies(2109).pop().expect("order amend");
    assert_eq!(body["stopPrice"], json!(1.21), "{body}");
    assert_eq!(body["takeProfit"], json!(1.15), "{body}");
    assert_eq!(body["volume"], json!(1_000_000), "{body}");
    let book = fake.book.lock().expect("book");
    let order = book
        .orders
        .iter()
        .find(|row| row.id == 7002)
        .expect("order");
    assert_eq!(order.price, Some(1.21));
    assert_eq!(order.take, Some(1.15));
}

/// 70.26 (2 reviewer): a closing deal whose timestamp runs slightly ahead of
/// the app clock is inside the forward skew margin of the history request.
#[tokio::test]
async fn an_unknown_order_with_a_slightly_future_deal_closes_as_adopted() {
    let (fake, url) = Fake::start_stateful(ACCESS, 0).await;
    let (state, _store) = state().await;
    let key = "unknown-clock-skew";
    let now = now_ms();
    let created_at = now / 1000;
    let intent = order_intent(OrderType::Market, None);
    let intent_json = serde_json::to_string(&intent).expect("intent");
    sqlx::query(
        "INSERT INTO broker_unknown_orders \
           (account_id, client_order_id, state, intent_json, ack_json, created_at) \
         VALUES ('old-account', ?, 'unknown', ?, NULL, ?)",
    )
    .bind(key)
    .bind(&intent_json)
    .bind(created_at)
    .execute(&state.pool)
    .await
    .expect("seed unknown order");
    {
        let mut book = fake.book.lock().expect("book");
        book.deals.push(json!({
            "dealId": 99_101,
            "orderId": 88_101,
            "symbolId": 1,
            "tradeSide": 1,
            "volume": 5_000_000,
            "filledVolume": 5_000_000,
            "executionPrice": 1.1001,
            "positionId": 9398,
            "executionTimestamp": now + 30_000,
            "dealStatus": 2,
            "label": key
        }));
    }
    let credentials =
        ocd::ctrader::Credentials::from_fields(credential(ACCESS).as_object().expect("object"))
            .expect("parses");
    let broker = CtraderBroker::open(
        &url,
        &credentials,
        "ctrader:",
        &ocd::net::Route::direct(),
        None,
        Some(UnknownStore::new(state.pool.clone(), "old-account")),
    )
    .await
    .expect("the order session opens");
    let broker = Arc::new(Mutex::new(broker));
    let result = on_wire(&broker, |adapter| {
        adapter.resolve_unknown("4242", key, UnknownResolution::Adopted)
    })
    .await;
    assert!(
        result.is_ok(),
        "a deal slightly ahead of the app clock was outside the history window: {result:?}"
    );
}

/// 70.26 (5): a position seen only through its closing deal has no entry deal
/// to take an entry time from. The adopted trade marks its entry time unknown
/// instead of using the closing deal's createTimestamp and showing a zero hold.
#[tokio::test]
async fn a_trade_seen_only_through_closing_deals_has_unknown_entry_time() {
    let (fake, url) = Fake::start_stateful(ACCESS, 0).await;
    let (state, _store) = state().await;
    state.set_ctrader_url(&url);
    let session = login(&state).await;
    let unlock = unlock_trading(&state, &session).await;
    let account = create_trading(&state, &session, credential(ACCESS), "demo").await;

    let key = "unknown-closing-only";
    drop_into_unknown(&fake, &state, &session, &unlock, &account, key, true).await;
    let at = now_ms();
    {
        let mut book = fake.book.lock().expect("book");
        let position_id = book
            .positions
            .first()
            .map(|position| position.id)
            .expect("delivered position");
        book.positions.clear();
        book.orders.clear();
        book.deals = vec![json!({
            "dealId": 9902,
            "orderId": 8802,
            "symbolId": 1,
            "tradeSide": 2,
            "volume": 5_000_000,
            "filledVolume": 5_000_000,
            "executionPrice": 1.11,
            "positionId": position_id,
            "createTimestamp": at,
            "executionTimestamp": at,
            "dealStatus": 2,
            "label": key,
            "closePositionDetail": {
                "entryPrice": 1.10,
                "grossProfit": 290,
                "swap": 0,
                "commission": -200,
                "balance": 100000,
                "moneyDigits": 2
            }
        })];
    }
    assert!(ocd::reconcile::scan(&state).await.expect("scan") >= 1);
    let (_, listed) = trading_json(
        &state,
        Method::GET,
        "/api/trading/reconciliation",
        None,
        &session,
        &unlock,
        &account,
    )
    .await;
    let id = listed["differences"]
        .as_array()
        .expect("differences")
        .iter()
        .find(|row| row["kind"] == json!("unknown_order") && row["subject"] == json!(key))
        .unwrap_or_else(|| panic!("no unknown row: {listed}"))["id"]
        .as_str()
        .expect("id")
        .to_owned();
    let (status, adopted) = trading_json(
        &state,
        Method::POST,
        &format!("/api/trading/reconciliation/{id}"),
        Some(json!({ "choice": "adopt" })),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{adopted}");

    let response = call(
        &state,
        request(
            Method::GET,
            &format!("/api/journal/trades?accounts={account}"),
            None,
            Some(&session),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let journal: Value = serde_json::from_str(&text(response).await).expect("journal");
    let trade = journal["trades"]
        .as_array()
        .expect("trades")
        .first()
        .unwrap_or_else(|| panic!("closing deal was not journalled: {journal}"));
    assert_eq!(
        trade["entryTimeUnknown"],
        json!(true),
        "the synthesized entry must be marked unknown: {trade}"
    );
}

/// 70.24 (5): when the deal history cannot be read the unknown order stays
/// unknown and the route says why, instead of closing it as not delivered.
#[tokio::test]
async fn an_unreadable_deal_history_keeps_the_unknown_order() {
    let (fake, url) = Fake::start_stateful(ACCESS, 1).await;
    let (state, _store) = state().await;
    state.set_ctrader_url(&url);
    let session = login(&state).await;
    let unlock = unlock_trading(&state, &session).await;
    let account = create_trading(&state, &session, credential(ACCESS), "demo").await;

    fake.drop_next_order();
    let (status, body) = trading_json(
        &state,
        Method::POST,
        "/api/trading/orders",
        Some(trade_body("unknown-unreadable", "ctrader:EURUSD", 0.2)),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], json!("unknown_outcome"), "{body}");
    fake.fail_deals();
    assert!(ocd::reconcile::scan(&state).await.expect("scan") >= 1);
    let (_, listed) = trading_json(
        &state,
        Method::GET,
        "/api/trading/reconciliation",
        None,
        &session,
        &unlock,
        &account,
    )
    .await;
    let id = listed["differences"]
        .as_array()
        .expect("differences")
        .iter()
        .find(|row| row["subject"] == json!("unknown-unreadable"))
        .unwrap_or_else(|| panic!("no unknown row: {listed}"))["id"]
        .as_str()
        .expect("id")
        .to_owned();
    let (status, refused) = trading_json(
        &state,
        Method::POST,
        &format!("/api/trading/reconciliation/{id}"),
        Some(json!({ "choice": "not_delivered" })),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert!(
        refused.to_string().to_lowercase().contains("history"),
        "{refused}"
    );
    let (_, orders) = trading_json(
        &state,
        Method::GET,
        &format!("/api/trading/accounts/{account}/orders"),
        None,
        &session,
        &unlock,
        &account,
    )
    .await;
    assert!(
        orders["orders"]
            .as_array()
            .expect("orders")
            .iter()
            .any(|row| {
                row["idempotency_key"] == json!("unknown-unreadable")
                    && row["status"] == json!("unknown")
            }),
        "the unknown row was dropped: {orders}"
    );
    let (status, body) = trading_json(
        &state,
        Method::POST,
        "/api/trading/orders",
        Some(trade_body("unknown-unreadable", "ctrader:EURUSD", 0.2)),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], json!("unknown_outcome"), "{body}");
}

/// 70.24 (5): closing an unknown order as not delivered refreshes the
/// snapshot and the balance from the venue.
#[tokio::test]
async fn not_delivered_refreshes_the_snapshot_and_balance() {
    let (fake, url) = Fake::start_stateful(ACCESS, 1).await;
    let broker = adapter(&url, ACCESS, false).await;
    let intent = order_intent(OrderType::Market, None);
    fake.drop_next_order();
    let error = {
        let intent = intent.clone();
        on_wire(&broker, move |adapter| {
            adapter.place("4242", &intent, "key-not-delivered")
        })
        .await
    }
    .expect_err("the answer was lost");
    assert!(matches!(error, BrokerError::UnknownOutcome(_)), "{error:?}");

    {
        let mut book = fake.book.lock().expect("book");
        book.balance = 123456;
        book.positions.push(BookPosition {
            id: 9500,
            symbol_id: 1,
            side: 1,
            volume: 1_000_000,
            price: 1.09,
            stop: None,
            take: None,
            opened_ms: 1_700_000_000_000,
            client_order_id: Some("manual-9500".to_owned()),
        });
    }
    on_wire(&broker, |adapter| {
        adapter.resolve_unknown("4242", "key-not-delivered", UnknownResolution::NotDelivered)
    })
    .await
    .expect("resolved as not delivered");
    let adapter = broker.lock().expect("broker");
    assert!(
        adapter.positions("4242").iter().any(|row| row.id == "9500"),
        "the new venue position did not reach the snapshot"
    );
    let balance = adapter.balance("4242").expect("balance");
    assert!(
        (balance.balance - 1234.56).abs() < 1e-6,
        "the balance was not refreshed: {}",
        balance.balance
    );
    assert!(adapter
        .orders("4242")
        .iter()
        .all(|row| row.idempotency_key != "key-not-delivered"));
}

/// 70.24 (5 reviewer): a deal history page claiming more records must not
/// close an unknown order as not delivered.
#[tokio::test]
async fn truncated_deal_history_keeps_the_unknown_order_and_refuses_not_delivered() {
    let (fake, url) = Fake::start_stateful(ACCESS, 1).await;
    let (state, _store) = state().await;
    state.set_ctrader_url(&url);
    let session = login(&state).await;
    let unlock = unlock_trading(&state, &session).await;
    let account = create_trading(&state, &session, credential(ACCESS), "demo").await;

    drop_into_unknown(
        &fake,
        &state,
        &session,
        &unlock,
        &account,
        "unknown-truncated",
        false,
    )
    .await;
    fake.truncate_deals();
    let id = unknown_difference_id(&state, &session, &unlock, &account, "unknown-truncated").await;
    let (status, refused) = trading_json(
        &state,
        Method::POST,
        &format!("/api/trading/reconciliation/{id}"),
        Some(json!({ "choice": "not_delivered" })),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert!(
        refused.to_string().to_lowercase().contains("history"),
        "{refused}"
    );
    assert_unknown_row_remains(&state, &session, &unlock, &account, "unknown-truncated").await;
}

/// 70.24 (5 reviewer): malformed deal history keeps the order unknown.
#[tokio::test]
async fn malformed_deal_history_keeps_the_unknown_order() {
    let (fake, url) = Fake::start_stateful(ACCESS, 1).await;
    let (state, _store) = state().await;
    state.set_ctrader_url(&url);
    let session = login(&state).await;
    let unlock = unlock_trading(&state, &session).await;
    let account = create_trading(&state, &session, credential(ACCESS), "demo").await;

    drop_into_unknown(
        &fake,
        &state,
        &session,
        &unlock,
        &account,
        "unknown-malformed",
        false,
    )
    .await;
    fake.malformed_deals();
    let id = unknown_difference_id(&state, &session, &unlock, &account, "unknown-malformed").await;
    let (status, refused) = trading_json(
        &state,
        Method::POST,
        &format!("/api/trading/reconciliation/{id}"),
        Some(json!({ "choice": "not_delivered" })),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert!(
        refused.to_string().to_lowercase().contains("history"),
        "{refused}"
    );
    assert_unknown_row_remains(&state, &session, &unlock, &account, "unknown-malformed").await;
}

/// 70.24 (5 reviewer): an unreadable deal history also refuses adoption.
#[tokio::test]
async fn an_unreadable_deal_history_keeps_the_unknown_order_on_adopt() {
    let (fake, url) = Fake::start_stateful(ACCESS, 0).await;
    let (state, _store) = state().await;
    state.set_ctrader_url(&url);
    let session = login(&state).await;
    let unlock = unlock_trading(&state, &session).await;
    let account = create_trading(&state, &session, credential(ACCESS), "demo").await;

    drop_into_unknown(
        &fake,
        &state,
        &session,
        &unlock,
        &account,
        "unknown-adopt-unreadable",
        true,
    )
    .await;
    fake.fail_deals();
    let id = unknown_difference_id(
        &state,
        &session,
        &unlock,
        &account,
        "unknown-adopt-unreadable",
    )
    .await;
    let (status, refused) = trading_json(
        &state,
        Method::POST,
        &format!("/api/trading/reconciliation/{id}"),
        Some(json!({ "choice": "adopt" })),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert!(
        refused.to_string().to_lowercase().contains("history"),
        "{refused}"
    );
    assert_unknown_row_remains(
        &state,
        &session,
        &unlock,
        &account,
        "unknown-adopt-unreadable",
    )
    .await;
    let trades: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM trades WHERE account_id = ?")
        .bind(&account)
        .fetch_one(&state.pool)
        .await
        .expect("trades");
    assert_eq!(trades, 0, "refused adoption still journaled a trade");
}

/// 70.24 (5 reviewer): a deal whose status is missing or not a valid status
/// must not be treated as filled.
#[tokio::test]
async fn an_invalid_deal_status_does_not_adopt_a_fill() {
    let (fake, url) = Fake::start_stateful(ACCESS, 0).await;
    let (state, _store) = state().await;
    state.set_ctrader_url(&url);
    let session = login(&state).await;
    let unlock = unlock_trading(&state, &session).await;
    let account = create_trading(&state, &session, credential(ACCESS), "demo").await;

    drop_into_unknown(
        &fake,
        &state,
        &session,
        &unlock,
        &account,
        "unknown-status",
        false,
    )
    .await;
    {
        let mut book = fake.book.lock().expect("book");
        book.deals.push(json!({
            "dealId": 9910,
            "orderId": 8810,
            "symbolId": 1,
            "tradeSide": 1,
            "volume": 2_000_000,
            "filledVolume": 2_000_000,
            "executionPrice": 1.1001,
            "positionId": 9310,
            "executionTimestamp": now_ms(),
            "label": "unknown-status"
        }));
    }
    let id = unknown_difference_id(&state, &session, &unlock, &account, "unknown-status").await;
    for status in [None, Some(99)] {
        {
            let mut book = fake.book.lock().expect("book");
            if let Some(deal) = book
                .deals
                .iter_mut()
                .find(|deal| deal.get("label") == Some(&json!("unknown-status")))
            {
                match status {
                    Some(value) => deal["dealStatus"] = json!(value),
                    None => {
                        deal.as_object_mut().expect("deal").remove("dealStatus");
                    }
                }
            }
        }
        let (code, refused) = trading_json(
            &state,
            Method::POST,
            &format!("/api/trading/reconciliation/{id}"),
            Some(json!({ "choice": "adopt" })),
            &session,
            &unlock,
            &account,
        )
        .await;
        assert_eq!(code, StatusCode::BAD_REQUEST, "{refused}");
        assert!(
            refused.to_string().to_lowercase().contains("deal"),
            "{refused}"
        );
        assert_unknown_row_remains(&state, &session, &unlock, &account, "unknown-status").await;
    }
}

/// 70.24 (5 reviewer): a rejected deal is adopted as rejected, never as a
/// fill, and the key replays that ack without another order.
#[tokio::test]
async fn a_rejected_deal_is_adopted_as_rejected() {
    let (fake, url) = Fake::start_stateful(ACCESS, 0).await;
    let (state, _store) = state().await;
    state.set_ctrader_url(&url);
    let session = login(&state).await;
    let unlock = unlock_trading(&state, &session).await;
    let account = create_trading(&state, &session, credential(ACCESS), "demo").await;

    drop_into_unknown(
        &fake,
        &state,
        &session,
        &unlock,
        &account,
        "unknown-rejected",
        false,
    )
    .await;
    {
        let mut book = fake.book.lock().expect("book");
        book.deals.push(json!({
            "dealId": 9920,
            "orderId": 8820,
            "symbolId": 1,
            "tradeSide": 1,
            "volume": 2_000_000,
            "filledVolume": 0,
            "executionPrice": 1.1001,
            "positionId": 9320,
            "executionTimestamp": now_ms(),
            "dealStatus": 4,
            "label": "unknown-rejected"
        }));
    }
    let id = unknown_difference_id(&state, &session, &unlock, &account, "unknown-rejected").await;
    let (status, adopted) = trading_json(
        &state,
        Method::POST,
        &format!("/api/trading/reconciliation/{id}"),
        Some(json!({ "choice": "adopt" })),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{adopted}");
    let ack_json: String = sqlx::query_scalar(
        "SELECT ack_json FROM broker_unknown_orders \
         WHERE account_id = ? AND client_order_id = 'unknown-rejected'",
    )
    .bind(&account)
    .fetch_one(&state.pool)
    .await
    .expect("ack json");
    let ack: Value = serde_json::from_str(&ack_json).expect("ack parses");
    assert_eq!(ack["status"], json!("rejected"), "{ack}");
    assert_eq!(ack["order_id"], json!("8820"), "{ack}");
    assert!(ack["filled_price"].is_null(), "{ack}");
    let sent = fake.order_bodies(2106).len();
    let (status, replayed) = trading_json(
        &state,
        Method::POST,
        "/api/trading/orders",
        Some(trade_body("unknown-rejected", "ctrader:EURUSD", 0.2)),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{replayed}");
    assert_eq!(replayed["order"]["status"], json!("rejected"), "{replayed}");
    assert_eq!(fake.order_bodies(2106).len(), sent);
    let trades: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM trades WHERE account_id = ?")
        .bind(&account)
        .fetch_one(&state.pool)
        .await
        .expect("trades");
    assert_eq!(trades, 0, "a rejected deal opened a trade");
}

/// 70.24 (5 reviewer): resolution reads reconcile (`2124`) before deal
/// history (`2133`), so a fill-and-close between the reads cannot hide.
#[tokio::test]
async fn resolution_checks_reconcile_before_deal_history() {
    let (fake, url) = Fake::start_stateful(ACCESS, 1).await;
    let (state, _store) = state().await;
    state.set_ctrader_url(&url);
    let session = login(&state).await;
    let unlock = unlock_trading(&state, &session).await;
    let account = create_trading(&state, &session, credential(ACCESS), "demo").await;

    drop_into_unknown(
        &fake,
        &state,
        &session,
        &unlock,
        &account,
        "unknown-order-reads",
        false,
    )
    .await;
    let id =
        unknown_difference_id(&state, &session, &unlock, &account, "unknown-order-reads").await;
    fake.frames.lock().expect("frames").clear();
    let (status, resolved) = trading_json(
        &state,
        Method::POST,
        &format!("/api/trading/reconciliation/{id}"),
        Some(json!({ "choice": "not_delivered" })),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{resolved}");
    let frames = fake.frames();
    let reconcile_at = frames
        .iter()
        .position(|kind| *kind == 2124)
        .unwrap_or_else(|| panic!("no reconcile frame: {frames:?}"));
    let deals_at = frames
        .iter()
        .position(|kind| *kind == 2133)
        .unwrap_or_else(|| panic!("no deal history frame: {frames:?}"));
    assert!(
        reconcile_at < deals_at,
        "deal history was read before reconcile: {frames:?}"
    );
}

/// 70.24 (5 reviewer): closing as not delivered refuses when the balance
/// cannot be refreshed, keeping the state untouched.
#[tokio::test]
async fn not_delivered_refuses_when_the_balance_refresh_fails() {
    let (fake, url) = Fake::start_stateful(ACCESS, 1).await;
    let (state, _store) = state().await;
    state.set_ctrader_url(&url);
    let session = login(&state).await;
    let unlock = unlock_trading(&state, &session).await;
    let account = create_trading(&state, &session, credential(ACCESS), "demo").await;

    drop_into_unknown(
        &fake,
        &state,
        &session,
        &unlock,
        &account,
        "unknown-balance",
        false,
    )
    .await;
    let id = unknown_difference_id(&state, &session, &unlock, &account, "unknown-balance").await;
    fake.fail_trader();
    let (status, refused) = trading_json(
        &state,
        Method::POST,
        &format!("/api/trading/reconciliation/{id}"),
        Some(json!({ "choice": "not_delivered" })),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert!(
        refused.to_string().to_lowercase().contains("balance"),
        "{refused}"
    );
    assert_unknown_row_remains(&state, &session, &unlock, &account, "unknown-balance").await;
}

async fn file_state(path: &std::path::Path) -> AppState {
    let pools = db::open(path).await.expect("db");
    let store = Arc::new(SecretStore::for_tests([9_u8; 32], pools.write.clone()));
    AppState::new(pools.write, "secret").with_secrets(Some(store))
}

/// 72.2 reviewer: unresolved unknown orders survive an adapter restart, both a
/// delivered order that can be adopted and one that can be closed as undelivered.
#[tokio::test]
async fn unresolved_unknown_orders_survive_a_restart() {
    let (fake, url) = Fake::start_stateful(ACCESS, 1).await;
    let path = std::env::temp_dir().join(format!(
        "ocd-ctrader-restart-{}-{}.db",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    let state = file_state(&path).await;
    state.set_ctrader_url(&url);
    let session = login(&state).await;
    let unlock = unlock_trading(&state, &session).await;
    let account = create_trading(&state, &session, credential(ACCESS), "demo").await;

    // Delivered but unanswered; restart the process (new AppState/adapter desk).
    fake.drop_next_order();
    fake.deliver_dropped();
    let (status, body) = trading_json(
        &state,
        Method::POST,
        "/api/trading/orders",
        Some(trade_body("restart-delivered", "ctrader:EURUSD", 0.25)),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], json!("unknown_outcome"), "{body}");
    assert_eq!(fake.order_bodies(2106).len(), 1);
    drop(state);

    let state = file_state(&path).await;
    state.set_ctrader_url(&url);
    let session = login(&state).await;
    let unlock = unlock_existing(&state, &session).await;
    let (status, orders) = trading_json(
        &state,
        Method::GET,
        &format!("/api/trading/accounts/{account}/orders"),
        None,
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{orders}");
    assert!(
        orders["orders"]
            .as_array()
            .expect("orders")
            .iter()
            .any(|row| {
                row["idempotency_key"] == json!("restart-delivered")
                    && row["status"] == json!("unknown")
            }),
        "the unknown order was lost across restart: {orders}"
    );
    let (status, body) = trading_json(
        &state,
        Method::POST,
        "/api/trading/orders",
        Some(trade_body("restart-delivered", "ctrader:EURUSD", 0.25)),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], json!("unknown_outcome"), "{body}");
    assert_eq!(
        fake.order_bodies(2106).len(),
        1,
        "the restored key was retried"
    );

    assert!(ocd::reconcile::scan(&state).await.expect("scan") >= 1);
    let (_, listed) = trading_json(
        &state,
        Method::GET,
        "/api/trading/reconciliation",
        None,
        &session,
        &unlock,
        &account,
    )
    .await;
    let row = listed["differences"]
        .as_array()
        .expect("differences")
        .iter()
        .find(|row| {
            row["kind"] == json!("unknown_order") && row["subject"] == json!("restart-delivered")
        })
        .unwrap_or_else(|| panic!("no unknown row after restart: {listed}"))
        .clone();
    let id = row["id"].as_str().expect("id").to_owned();
    let (status, adopted) = trading_json(
        &state,
        Method::POST,
        &format!("/api/trading/reconciliation/{id}"),
        Some(json!({ "choice": "adopt" })),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{adopted}");
    let (_, positions) = trading_json(
        &state,
        Method::GET,
        &format!("/api/trading/accounts/{account}/positions"),
        None,
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(
        positions["positions"].as_array().expect("positions").len(),
        1,
        "{positions}"
    );

    // Undelivered and unanswered; restart again, then close as not delivered.
    fake.drop_next_order();
    let (status, body) = trading_json(
        &state,
        Method::POST,
        "/api/trading/orders",
        Some(trade_body("restart-undelivered", "ctrader:EURUSD", 0.15)),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], json!("unknown_outcome"), "{body}");
    let sent = fake.order_bodies(2106).len();
    drop(state);

    let state = file_state(&path).await;
    state.set_ctrader_url(&url);
    let session = login(&state).await;
    let unlock = unlock_existing(&state, &session).await;
    let (status, orders) = trading_json(
        &state,
        Method::GET,
        &format!("/api/trading/accounts/{account}/orders"),
        None,
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{orders}");
    assert!(
        orders["orders"]
            .as_array()
            .expect("orders")
            .iter()
            .any(|row| {
                row["idempotency_key"] == json!("restart-undelivered")
                    && row["status"] == json!("unknown")
            }),
        "the second unknown order was lost across restart: {orders}"
    );
    let (status, body) = trading_json(
        &state,
        Method::POST,
        "/api/trading/orders",
        Some(trade_body("restart-undelivered", "ctrader:EURUSD", 0.15)),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], json!("unknown_outcome"), "{body}");
    assert_eq!(
        fake.order_bodies(2106).len(),
        sent,
        "the restored key was retried"
    );

    assert!(ocd::reconcile::scan(&state).await.expect("scan") >= 1);
    let (_, listed) = trading_json(
        &state,
        Method::GET,
        "/api/trading/reconciliation",
        None,
        &session,
        &unlock,
        &account,
    )
    .await;
    let row = listed["differences"]
        .as_array()
        .expect("differences")
        .iter()
        .find(|row| {
            row["kind"] == json!("unknown_order") && row["subject"] == json!("restart-undelivered")
        })
        .unwrap_or_else(|| panic!("no unknown row after restart: {listed}"))
        .clone();
    let id = row["id"].as_str().expect("id").to_owned();
    let (status, resolved) = trading_json(
        &state,
        Method::POST,
        &format!("/api/trading/reconciliation/{id}"),
        Some(json!({ "choice": "not_delivered" })),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{resolved}");
    let (status, body) = trading_json(
        &state,
        Method::POST,
        "/api/trading/orders",
        Some(trade_body("restart-undelivered", "ctrader:EURUSD", 0.15)),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(path.with_extension("db-wal"));
    let _ = std::fs::remove_file(path.with_extension("db-shm"));
}

// ── 73.18: a cTrader account linked to the data source credential ──────────

async fn create_linked_source(state: &AppState, token: &str, environment: &str) -> String {
    let response = call(
        state,
        request(
            Method::POST,
            "/api/sources",
            Some(json!({
                "kind": "ctrader",
                "label": "cTrader data",
                "environment": environment,
                "fields": {
                    "client_id": "app-1",
                    "client_secret": CLIENT_SECRET,
                    "access_token": ACCESS,
                    "refresh_token": REFRESH
                }
            })),
            Some(token),
        ),
    )
    .await;
    let status = response.status();
    let body = text(response).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    serde_json::from_str::<Value>(&body).expect("source json")["id"]
        .as_str()
        .expect("source id")
        .to_owned()
}

async fn create_linked(
    state: &AppState,
    token: &str,
    source: &str,
    mode: &str,
    label: &str,
) -> (StatusCode, Value) {
    let response = call(
        state,
        request(
            Method::POST,
            "/api/accounts",
            Some(json!({
                "label": label,
                "platform": "ctrader",
                "mode": mode,
                "credentialSource": source,
                "login": "1001"
            })),
            Some(token),
        ),
    )
    .await;
    let status = response.status();
    let body = text(response).await;
    (
        status,
        serde_json::from_str(&body).unwrap_or(Value::String(body)),
    )
}

async fn source_fields(state: &AppState, source: &str) -> Map<String, Value> {
    let user_id: i64 = sqlx::query_scalar("SELECT user_id FROM sources WHERE id = ?")
        .bind(source)
        .fetch_one(&state.pool)
        .await
        .expect("source owner");
    let row = sources::one(&state.pool, user_id, source)
        .await
        .expect("source query")
        .expect("source row");
    sources::credential(state, &row)
        .await
        .expect("source credential")
        .expect("stored fields")
}

#[tokio::test]
async fn a_linked_account_shares_one_token_pair_and_never_copies_the_secret() {
    let (fake, url) = Fake::start(FRESH_ACCESS).await;
    let (state, _store) = state().await;
    state.set_ctrader_url(&url);
    let token = login(&state).await;
    let source = create_linked_source(&state, &token, "demo").await;

    let (status, created) =
        create_linked(&state, &token, &source, "demo", "Pepperstone linked").await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let id = created["id"].as_str().expect("id").to_owned();
    assert_eq!(created["credentialSource"], json!(source));
    assert!(created.get("credential").is_none(), "{created}");

    let (secret_id, credential_source): (Option<String>, Option<String>) =
        sqlx::query_as("SELECT secret_id, credential_source FROM accounts WHERE id = ?")
            .bind(&id)
            .fetch_one(&state.pool)
            .await
            .expect("account row");
    assert!(
        secret_id.is_none(),
        "the account stored a secret of its own"
    );
    assert_eq!(credential_source.as_deref(), Some(source.as_str()));
    let secrets: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM secrets")
        .fetch_one(&state.pool)
        .await
        .expect("secrets");
    assert_eq!(secrets, 1, "only the data source owns a secret");

    // Test through the account: the fake forces a refresh, which must land on
    // the source row, not in a second account secret.
    let response = call(
        &state,
        request(
            Method::POST,
            &format!("/api/accounts/{id}/test"),
            None,
            Some(&token),
        ),
    )
    .await;
    let body = text(response).await;
    let result: Value = serde_json::from_str(&body).expect("test result");
    assert_eq!(result["ok"], json!(true), "{body}");
    assert_eq!(
        result["accounts"].as_array().map(Vec::len),
        Some(2),
        "{body}"
    );

    let fields = source_fields(&state, &source).await;
    assert_eq!(fields.get("access_token"), Some(&json!(FRESH_ACCESS)));
    assert_eq!(fields.get("refresh_token"), Some(&json!(FRESH_REFRESH)));

    let response = call(
        &state,
        request(
            Method::GET,
            &format!("/api/accounts/{id}"),
            None,
            Some(&token),
        ),
    )
    .await;
    let body = text(response).await;
    let account: Value = serde_json::from_str(&body).expect("account");
    assert_eq!(account["connected"], json!(true), "{body}");
    assert_eq!(account["environment"], json!("demo"), "{body}");
    assert_eq!(account["login"], json!("1001"), "{body}");

    // The source test now uses the pair written by the account; no refresh.
    let before = fake.frames().iter().filter(|kind| **kind == 2173).count();
    let response = call(
        &state,
        request(
            Method::POST,
            &format!("/api/sources/{source}/test"),
            None,
            Some(&token),
        ),
    )
    .await;
    let body = text(response).await;
    let probe: Value = serde_json::from_str(&body).expect("source test");
    assert_eq!(probe["ok"], json!(true), "{body}");
    assert_eq!(
        fake.frames().iter().filter(|kind| **kind == 2173).count(),
        before,
        "the source refreshed unnecessarily"
    );

    // Deleting the linked source is refused, naming the account.
    let refused = call(
        &state,
        request(
            Method::DELETE,
            &format!("/api/sources/{source}"),
            None,
            Some(&token),
        ),
    )
    .await;
    let status = refused.status();
    let body = text(refused).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body.contains("Pepperstone linked"), "{body}");

    // Deleting the account leaves the source and its pair alone.
    let gone = call(
        &state,
        request(
            Method::DELETE,
            &format!("/api/accounts/{id}"),
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(gone.status(), StatusCode::OK);
    assert!(sources::one(
        &state.pool,
        sqlx::query_scalar::<_, i64>("SELECT user_id FROM sources WHERE id = ?")
            .bind(&source)
            .fetch_one(&state.pool)
            .await
            .expect("owner"),
        &source
    )
    .await
    .expect("query")
    .is_some());
    assert_eq!(
        source_fields(&state, &source).await.get("access_token"),
        Some(&json!(FRESH_ACCESS))
    );
}

#[tokio::test]
async fn a_source_refresh_is_read_by_the_linked_account() {
    let (fake, url) = Fake::start(FRESH_ACCESS).await;
    let (state, _store) = state().await;
    state.set_ctrader_url(&url);
    let token = login(&state).await;
    let source = create_linked_source(&state, &token, "demo").await;
    let (status, created) =
        create_linked(&state, &token, &source, "demo", "Pepperstone linked").await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let id = created["id"].as_str().expect("id").to_owned();

    // The source test refreshes the dead initial pair into the source row.
    let response = call(
        &state,
        request(
            Method::POST,
            &format!("/api/sources/{source}/test"),
            None,
            Some(&token),
        ),
    )
    .await;
    let body = text(response).await;
    let probe: Value = serde_json::from_str(&body).expect("source test");
    assert_eq!(probe["ok"], json!(true), "{body}");
    assert_eq!(
        source_fields(&state, &source).await.get("access_token"),
        Some(&json!(FRESH_ACCESS))
    );

    // The account reads that same pair: no second refresh.
    let before = fake.frames().iter().filter(|kind| **kind == 2173).count();
    let response = call(
        &state,
        request(
            Method::POST,
            &format!("/api/accounts/{id}/test"),
            None,
            Some(&token),
        ),
    )
    .await;
    let body = text(response).await;
    let result: Value = serde_json::from_str(&body).expect("account test");
    assert_eq!(result["ok"], json!(true), "{body}");
    assert_eq!(
        fake.frames().iter().filter(|kind| **kind == 2173).count(),
        before,
        "the account refreshed a current pair: frames={:?} tokens={:?}",
        fake.frames(),
        fake.tokens()
    );
}

#[tokio::test]
async fn linked_account_mode_and_other_users_source_are_refused() {
    let (state, _store) = state().await;
    let token = login(&state).await;
    let source = create_linked_source(&state, &token, "demo").await;

    let (status, refused) = create_linked(&state, &token, &source, "live", "Wrong mode").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    let message = refused["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("demo") && message.contains("live"),
        "{refused}"
    );

    ocd::users::create_user(&state.pool, "second", "pw2")
        .await
        .expect("second user");
    let second = support::login_as(&state, "second", "pw2").await;
    let (status, refused) = create_linked(&state, &second, &source, "demo", "Stolen").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    let second_id: i64 = sqlx::query_scalar("SELECT id FROM users WHERE name = 'second'")
        .fetch_one(&state.pool)
        .await
        .expect("second id");
    let owned: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM accounts WHERE user_id = ?")
        .bind(second_id)
        .fetch_one(&state.pool)
        .await
        .expect("count");
    assert_eq!(owned, 0);
}

#[tokio::test]
async fn linked_account_responses_carry_no_credential() {
    let logs = Logs::default();
    let _ = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(logs.clone())
        .with_max_level(tracing::Level::DEBUG)
        .try_init();
    let (_fake, url) = Fake::start(FRESH_ACCESS).await;
    let (state, _store) = state().await;
    state.set_ctrader_url(&url);
    let token = login(&state).await;
    let mut bodies = Vec::new();
    let response = call(
        &state,
        request(
            Method::POST,
            "/api/sources",
            Some(json!({
                "kind": "ctrader",
                "label": "cTrader data",
                "environment": "demo",
                "fields": {
                    "client_id": "app-1",
                    "client_secret": CLIENT_SECRET,
                    "access_token": ACCESS,
                    "refresh_token": REFRESH
                }
            })),
            Some(&token),
        ),
    )
    .await;
    let source_body = text(response).await;
    let source = serde_json::from_str::<Value>(&source_body).expect("source")["id"]
        .as_str()
        .expect("source id")
        .to_owned();
    bodies.push(source_body);
    let (status, created) =
        create_linked(&state, &token, &source, "demo", "Pepperstone linked").await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let id = created["id"].as_str().expect("id").to_owned();
    bodies.push(created.to_string());
    for (method, uri, body) in [
        (Method::GET, "/api/accounts".to_owned(), None),
        (Method::GET, format!("/api/accounts/{id}"), None),
        (Method::POST, format!("/api/accounts/{id}/test"), None),
        (
            Method::PATCH,
            format!("/api/accounts/{id}"),
            Some(json!({ "login": "1001" })),
        ),
        (Method::GET, "/api/sources".to_owned(), None),
        (Method::POST, format!("/api/sources/{source}/test"), None),
        (Method::DELETE, format!("/api/sources/{source}"), None),
    ] {
        bodies.push(text(call(&state, request(method, &uri, body, Some(&token))).await).await);
    }
    let joined = bodies.join("\n");
    for secret in [ACCESS, REFRESH, CLIENT_SECRET, FRESH_ACCESS, FRESH_REFRESH] {
        assert!(
            !joined.contains(secret),
            "a linked response carries {secret}: {joined}"
        );
    }
    let audit: String =
        sqlx::query_scalar("SELECT COALESCE(GROUP_CONCAT(detail_json, ' '), '') FROM audit")
            .fetch_one(&state.pool)
            .await
            .expect("audit");
    for (what, haystack) in [("an audit row", audit), ("the log", logs.text())] {
        for secret in [ACCESS, REFRESH, CLIENT_SECRET, FRESH_ACCESS, FRESH_REFRESH] {
            assert!(
                !haystack.contains(secret),
                "{what} carries {secret}: {haystack}"
            );
        }
    }
}

#[tokio::test]
async fn linked_account_keeps_ctrader_credentials_loaded_from_the_source() {
    let (state, _store) = state().await;
    let token = login(&state).await;
    let source = create_linked_source(&state, &token, "demo").await;
    let (status, created) =
        create_linked(&state, &token, &source, "demo", "Pepperstone linked").await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let found = accounts::ctrader_credentials(&state, |_| None).await;
    assert_eq!(
        found.len(),
        1,
        "linked account missing from the feed credentials"
    );
    assert_eq!(found[0].tokens.access_token, ACCESS);
    assert_eq!(found[0].environment.as_str(), "demo");
}

#[tokio::test]
async fn clearing_a_linked_sources_fields_is_refused() {
    let (state, _store) = state().await;
    let token = login(&state).await;
    let source = create_linked_source(&state, &token, "demo").await;
    let (status, created) =
        create_linked(&state, &token, &source, "demo", "Pepperstone linked").await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let response = call(
        &state,
        request(
            Method::PATCH,
            &format!("/api/sources/{source}"),
            Some(json!({ "fields": {} })),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn replacing_a_linked_sources_fields_needs_the_pin_when_the_account_has_a_route() {
    let (state, _store) = state().await;
    let token = login(&state).await;
    let source = create_linked_source(&state, &token, "demo").await;
    let (status, created) =
        create_linked(&state, &token, &source, "demo", "Pepperstone linked").await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let id = created["id"].as_str().expect("id");
    sqlx::query("UPDATE accounts SET proxy_id = 'direct', fallback_direct = 1 WHERE id = ?")
        .bind(id)
        .execute(&state.pool)
        .await
        .expect("route");
    let response = call(
        &state,
        request(
            Method::PATCH,
            &format!("/api/sources/{source}"),
            Some(json!({
                "fields": {
                    "client_id": "app-1",
                    "client_secret": CLIENT_SECRET,
                    "access_token": FRESH_ACCESS,
                    "refresh_token": FRESH_REFRESH
                }
            })),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let body: Value = serde_json::from_str(&text(response).await).expect("refusal");
    assert_eq!(body["error"]["code"], json!("pin_required"), "{body}");
}

#[tokio::test]
async fn clearing_linked_account_tags_keeps_its_login_and_credentials() {
    let (state, _store) = state().await;
    let token = login(&state).await;
    let source = create_linked_source(&state, &token, "demo").await;
    let (status, created) =
        create_linked(&state, &token, &source, "demo", "Pepperstone linked").await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let id = created["id"].as_str().expect("id").to_owned();

    let login_col: Option<String> = sqlx::query_scalar("SELECT login FROM accounts WHERE id = ?")
        .bind(&id)
        .fetch_one(&state.pool)
        .await
        .expect("login column");
    assert_eq!(login_col.as_deref(), Some("1001"));

    let response = call(
        &state,
        request(
            Method::PATCH,
            &format!("/api/accounts/{id}"),
            Some(json!({ "tags": [] })),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let account = serde_json::from_str::<Value>(&text(response).await).expect("account");
    assert_eq!(account["login"], json!("1001"));
    assert_eq!(account["tags"], json!([]));

    let (login_col, tags): (Option<String>, String) =
        sqlx::query_as("SELECT login, tags FROM accounts WHERE id = ?")
            .bind(&id)
            .fetch_one(&state.pool)
            .await
            .expect("row");
    assert_eq!(login_col.as_deref(), Some("1001"));
    assert_eq!(tags, "[]");

    let found = accounts::ctrader_credentials(&state, |_| None).await;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].login.as_deref(), Some("1001"));
}

/// 73.21c: a long UI key fits the venue's 50-character `clientOrderId` by a
/// deterministic hash, stays full in the broker ledger, and keeps idempotency.
#[tokio::test]
async fn a_long_route_key_is_hashed_for_the_venue_and_kept_in_the_ledger() {
    let (fake, url) = Fake::start(ACCESS).await;
    let (state, _store) = state().await;
    state.set_ctrader_url(&url);
    let session = login(&state).await;
    let unlock = unlock_trading(&state, &session).await;
    let account = create_trading(&state, &session, credential(ACCESS), "demo").await;

    let long_key = format!(
        "{}:{}",
        "3f2a9c1e-4b7d-4f2a-9c1e-4b7d4f2a9c1e", "5a6b7c8d-9e0f-4a1b-8c2d-3e4f5a6b7c8d"
    );
    assert!(long_key.len() > 50, "test key must exceed the venue limit");

    let (status, placed) = trading_json(
        &state,
        Method::POST,
        "/api/trading/orders",
        Some(trade_body(&long_key, "ctrader:EURUSD", 0.2)),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{placed}");
    let sent = fake.order_bodies(2106);
    assert_eq!(sent.len(), 1);
    let wire = sent[0]["clientOrderId"]
        .as_str()
        .expect("wire clientOrderId")
        .to_owned();
    assert!(
        wire.len() <= 50,
        "venue key is {} characters: {wire}",
        wire.len()
    );
    assert!(
        wire.starts_with("v1:"),
        "the wire key has a stable prefix: {wire}"
    );
    assert_ne!(wire, long_key);

    // A retry of the same full key answers the first ack and sends nothing new.
    let (status, again) = trading_json(
        &state,
        Method::POST,
        "/api/trading/orders",
        Some(trade_body(&long_key, "ctrader:EURUSD", 0.2)),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["order"], placed["order"]);
    assert_eq!(
        fake.order_bodies(2106).len(),
        1,
        "the retry sent a second order"
    );

    // A different long key gets a different venue key and reaches the wire.
    let other_key = format!(
        "{}:{}",
        "0f1e2d3c-4b5a-4697-8879-6a5b4c3d2e1f", "1a2b3c4d-5e6f-4708-8192-3a4b5c6d7e8f"
    );
    assert!(other_key.len() > 50);
    let (status, other) = trading_json(
        &state,
        Method::POST,
        "/api/trading/orders",
        Some(trade_body(&other_key, "ctrader:EURUSD", 0.2)),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{other}");
    let sent = fake.order_bodies(2106);
    assert_eq!(sent.len(), 2);
    let wire_other = sent[1]["clientOrderId"].as_str().expect("second wire key");
    assert!(wire_other.len() <= 50);
    assert_ne!(wire_other, wire, "two long keys collided on the wire");

    // A short key that spells the hashed form is a different key; it must be
    // hashed again instead of colliding with the long key that produced it.
    let (status, escaped) = trading_json(
        &state,
        Method::POST,
        "/api/trading/orders",
        Some(trade_body(&wire, "ctrader:EURUSD", 0.2)),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{escaped}");
    let sent = fake.order_bodies(2106);
    assert_eq!(sent.len(), 3);
    let escaped_wire = sent[2]["clientOrderId"].as_str().expect("hashed-form key");
    assert!(escaped_wire.len() <= 50);
    assert_ne!(
        escaped_wire, wire,
        "a short key collided with the hashed key"
    );

    let stored: Vec<String> = sqlx::query_scalar(
        "SELECT client_order_id FROM broker_unknown_orders \
         WHERE account_id = ? AND state = 'seen' ORDER BY rowid",
    )
    .bind(&account)
    .fetch_all(&state.pool)
    .await
    .expect("broker ledger");
    assert!(stored.contains(&long_key), "{stored:?}");
    assert!(stored.contains(&other_key), "{stored:?}");
}

/// 73.21c: an agent's raw key is scoped to <=50 before the cTrader broker and
/// retries still answer the same accepted order.
#[tokio::test]
async fn a_long_agent_key_stays_short_for_ctrader_and_retries_once() {
    let (fake, url) = Fake::start(ACCESS).await;
    let (state, _store) = state().await;
    state.set_ctrader_url(&url);
    let session = login(&state).await;
    let unlock = unlock_trading(&state, &session).await;
    let account = create_trading(&state, &session, credential(ACCESS), "demo").await;

    let mut create = request(
        Method::POST,
        "/api/api-tokens",
        Some(json!({
            "label": "bot",
            "scopes": ["trade"],
            "maxLots": 1.0,
            "symbols": ["EURUSD"]
        })),
        Some(&session),
    );
    create.headers_mut().append(
        header::COOKIE,
        format!("ocd_trading={unlock}").parse().expect("cookie"),
    );
    let response = call(&state, create).await;
    assert_eq!(response.status(), StatusCode::OK);
    let created: Value = serde_json::from_str(&text(response).await).expect("token body");
    let token = created["token"].as_str().expect("token").to_owned();
    let token_id = created["tokenInfo"]["id"]
        .as_str()
        .expect("token id")
        .to_owned();
    sqlx::query(
        "INSERT INTO agent_modes (token_id, account_id, mode, symbols, created_at, updated_at) \
         VALUES (?, ?, 'auto', '[]', 0, 0)",
    )
    .bind(&token_id)
    .bind(&account)
    .execute(&state.pool)
    .await
    .expect("mode row");

    let raw_key = format!("agent-order-{}", "k".repeat(70));
    assert!(raw_key.len() > 50);
    let execute = |key: &str| {
        let payload = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "order_execute",
                "arguments": {
                    "accountId": account,
                    "symbol": "EURUSD",
                    "side": "buy",
                    "kind": "market",
                    "lots": 0.2,
                    "idempotencyKey": key
                }
            }
        });
        let mut req = request(Method::POST, "/mcp", Some(payload), None);
        req.headers_mut().insert(
            header::AUTHORIZATION,
            format!("Bearer {token}").parse().expect("auth"),
        );
        req
    };

    let response = call(&state, execute(&raw_key)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let first: Value = serde_json::from_str(&text(response).await).expect("mcp reply");
    assert_ne!(first["result"]["isError"], json!(true), "{first}");
    let sent = fake.order_bodies(2106);
    assert_eq!(sent.len(), 1);
    let wire = sent[0]["clientOrderId"]
        .as_str()
        .expect("wire clientOrderId");
    assert!(
        wire.len() <= 50,
        "agent key is {} characters: {wire}",
        wire.len()
    );
    assert_ne!(wire, raw_key);

    let response = call(&state, execute(&raw_key)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let retry: Value = serde_json::from_str(&text(response).await).expect("retry reply");
    assert_eq!(retry, first);
    assert_eq!(
        fake.order_bodies(2106).len(),
        1,
        "the retry sent a second order"
    );

    let accepted_key: String =
        sqlx::query_scalar("SELECT idempotency_key FROM agent_acceptances WHERE token_id = ?")
            .bind(&token_id)
            .fetch_one(&state.pool)
            .await
            .expect("agent ledger");
    assert_eq!(accepted_key, raw_key);
}

/// 73.21c: unknown resolution matches the venue by the hashed key and keeps
/// the full long key in the ledger.
#[tokio::test]
async fn a_long_unknown_key_resolves_by_its_venues_hash() {
    let (fake, url) = Fake::start_stateful(ACCESS, 1).await;
    let (state, _store) = state().await;
    state.set_ctrader_url(&url);
    let session = login(&state).await;
    let unlock = unlock_trading(&state, &session).await;
    let account = create_trading(&state, &session, credential(ACCESS), "demo").await;
    let long_key = format!("unknown-long-{}", "x".repeat(60));
    assert!(long_key.len() > 50);

    drop_into_unknown(&fake, &state, &session, &unlock, &account, &long_key, true).await;
    let id = unknown_difference_id(&state, &session, &unlock, &account, &long_key).await;

    let (status, refused) = trading_json(
        &state,
        Method::POST,
        &format!("/api/trading/reconciliation/{id}"),
        Some(json!({ "choice": "not_delivered" })),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");

    let (status, adopted) = trading_json(
        &state,
        Method::POST,
        &format!("/api/trading/reconciliation/{id}"),
        Some(json!({ "choice": "adopt" })),
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{adopted}");

    let (status, positions) = trading_json(
        &state,
        Method::GET,
        &format!("/api/trading/accounts/{account}/positions"),
        None,
        &session,
        &unlock,
        &account,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{positions}");
    let rows = positions["positions"].as_array().expect("positions");
    assert_eq!(rows.len(), 1, "{positions}");
    assert_eq!(rows[0]["lots"], json!(0.2), "{positions}");

    let stored: (String, Option<String>) = sqlx::query_as(
        "SELECT state, ack_json FROM broker_unknown_orders \
         WHERE account_id = ? AND client_order_id = ?",
    )
    .bind(&account)
    .bind(&long_key)
    .fetch_one(&state.pool)
    .await
    .expect("full key in the ledger");
    assert_eq!(stored.0, "seen");
    assert!(stored.1.is_some());
}

//! cTrader Open API: the handshake half of section 31 (docs/ROADMAP.md → 50.1,
//! docs/CTRADER.md).
//!
//! JSON over WebSocket on `wss://{demo,live}.ctraderapi.com:5036`, one text
//! frame per message: `{"clientMsgId","payloadType","payload"}`. Errors come as
//! their own message (`2142`), not as a failed response.
//!
//! This module is deliberately only what an account needs to prove itself:
//! app auth (`2100`) → account list by token (`2149`) → account auth (`2102`),
//! plus the in-protocol refresh (`2173`). Candles and spots are 31.2/31.3 and
//! are not here. Order messages are never constructed.
//!
//! A refresh invalidates the old pair on the server, so the new one is handed
//! to `SaveTokens` **before** it is used.

use std::{
    collections::{HashMap, HashSet},
    fmt,
    sync::{Arc, Mutex},
    time::Duration,
};

use futures_util::{SinkExt, StreamExt};
use oc_core::stepper::Anchor;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use tokio_tungstenite::tungstenite::Message;

use crate::{
    oanda::{Candle, CandleRequest, Instrument, Symbol},
    pricing::{BoxFuture, LineFeed, PriceSource, Tick},
    source::{MarketSource, SourceId, VenueSymbol},
};

/// The proxy drops an idle socket, so the feed sends a heartbeat this often
/// (docs/CTRADER.md → heartbeat).
pub const HEARTBEAT_EVERY: Duration = Duration::from_secs(10);

/// Payload types this module uses; the numbers are from
/// `openapi-proto-messages`, never derived from a neighbour.
pub mod payload {
    pub const HEARTBEAT: u16 = 51;
    pub const SYMBOLS: u16 = 2114;
    pub const SYMBOLS_RES: u16 = 2115;
    pub const SYMBOL_BY_ID: u16 = 2116;
    pub const SYMBOL_BY_ID_RES: u16 = 2117;
    pub const TRENDBARS: u16 = 2137;
    pub const TRENDBARS_RES: u16 = 2138;
    pub const SUBSCRIBE_SPOTS: u16 = 2127;
    pub const SUBSCRIBE_SPOTS_RES: u16 = 2128;
    pub const UNSUBSCRIBE_SPOTS: u16 = 2129;
    pub const UNSUBSCRIBE_SPOTS_RES: u16 = 2130;
    pub const SPOT: u16 = 2131;
    pub const ACCOUNTS_INVALIDATED: u16 = 2147;
    pub const ERROR: u16 = 50;
    pub const APP_AUTH: u16 = 2100;
    pub const APP_AUTH_RES: u16 = 2101;
    pub const ACCOUNT_AUTH: u16 = 2102;
    pub const ACCOUNT_AUTH_RES: u16 = 2103;
    pub const ERROR_PLATFORM: u16 = 2142;
    pub const ACCOUNT_LIST: u16 = 2149;
    pub const TRADER: u16 = 2121;
    pub const TRADER_RES: u16 = 2122;
    pub const ASSET_LIST: u16 = 2112;
    pub const ASSET_LIST_RES: u16 = 2113;
    pub const RECONCILE: u16 = 2124;
    pub const RECONCILE_RES: u16 = 2125;
    // 57.1: the execution messages. The feed never sends these; the order
    // adapter does.
    pub const NEW_ORDER: u16 = 2106;
    pub const CANCEL_ORDER: u16 = 2108;
    pub const AMEND_ORDER: u16 = 2109;
    pub const AMEND_POSITION_SLTP: u16 = 2110;
    pub const CLOSE_POSITION: u16 = 2111;
    pub const EXECUTION_EVENT: u16 = 2126;
    pub const ORDER_ERROR: u16 = 2132;
    /// 70.24 (5): an unknown order may already have filled and closed; the
    /// deal history is the only place a closed fill still names its label.
    pub const DEAL_LIST: u16 = 2133;
    pub const DEAL_LIST_RES: u16 = 2134;
    pub const ACCOUNT_LIST_RES: u16 = 2150;
    pub const REFRESH_TOKEN: u16 = 2173;
    pub const REFRESH_TOKEN_RES: u16 = 2174;
}

/// No reply in this long is a dead connection, not a slow market.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

/// `ProtoOASymbolDistanceType.SYMBOL_DISTANCE_IN_PERCENTAGE`; `…IN_POINTS` is 1.
pub const DISTANCE_IN_PERCENTAGE: i64 = 2;

/// `ProtoOAExecutionType.ORDER_ACCEPTED`: the venue took the request, the
/// outcome follows as its own event.
pub const EXECUTION_ACCEPTED: i64 = 2;

/// True for the execution types that are an order's own life. `SWAP` (9), a
/// deposit or withdrawal (10) and a bonus (12) are pushed on the same account
/// and answer nothing.
pub fn is_order_event(execution: i64) -> bool {
    matches!(execution, 2..=8 | 11)
}

/// What a pushed execution frame has to name to be *this* request's answer.
#[derive(Clone, Copy, Default)]
pub struct Expect<'a> {
    client_order_id: Option<&'a str>,
    order_id: Option<i64>,
    position_id: Option<i64>,
    /// A pending order's outcome is `ORDER_ACCEPTED`: it rests at the venue
    /// until it triggers, so waiting for a fill would always time out. A market
    /// order reads on to its fill.
    accepted_is_final: bool,
}

impl<'a> Expect<'a> {
    /// A new market order: matched by the key it was sent with, and answered
    /// by the fill, not by the acceptance.
    pub fn client(key: &'a str) -> Self {
        Self {
            client_order_id: Some(key),
            ..Self::default()
        }
    }

    /// A new pending order: accepted is as far as it gets today.
    pub fn resting(key: &'a str) -> Self {
        Self {
            accepted_is_final: true,
            ..Self::client(key)
        }
    }

    pub fn order(id: i64) -> Self {
        Self {
            order_id: Some(id),
            ..Self::default()
        }
    }

    pub fn position(id: i64) -> Self {
        Self {
            position_id: Some(id),
            ..Self::default()
        }
    }

    /// `accepted` is the order id of the `ORDER_ACCEPTED` frame for this
    /// request, when one came first: a terminal frame that leaves the key off
    /// must then carry that id, or it is another order's outcome.
    fn matches(&self, answer: &Value, accepted: Option<i64>) -> bool {
        // A stop-out or any other server-side action is not an answer.
        if answer.get("isServerEvent").and_then(Value::as_bool) == Some(true) {
            return false;
        }
        let order = answer.get("order").unwrap_or(&Value::Null);
        let position = answer.get("position").unwrap_or(&Value::Null);
        let deal = answer.get("deal").unwrap_or(&Value::Null);
        let number = |value: Option<&Value>| value.and_then(Value::as_i64);
        let order_id = number(order.get("orderId")).or_else(|| number(deal.get("orderId")));
        let position_id =
            number(position.get("positionId")).or_else(|| number(deal.get("positionId")));
        if let Some(key) = self.client_order_id {
            return match order.get("clientOrderId").and_then(Value::as_str) {
                Some(carried) => carried == key,
                // The event may leave the key off; the id the venue accepted
                // is what is left to correlate on.
                None => accepted.is_none_or(|id| order_id == Some(id)),
            };
        }
        if let Some(id) = self.order_id {
            return order_id == Some(id);
        }
        if let Some(id) = self.position_id {
            return position_id == Some(id);
        }
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Env {
    Demo,
    Live,
}

impl Env {
    pub fn url(self) -> &'static str {
        match self {
            Self::Demo => "wss://demo.ctraderapi.com:5036",
            Self::Live => "wss://live.ctraderapi.com:5036",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Demo => "demo",
            Self::Live => "live",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "demo" => Some(Self::Demo),
            "live" => Some(Self::Live),
            _ => None,
        }
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: String,
}

/// A credential never appears in a log line: this type reaches `tracing` when
/// the account list is dumped, so `Debug` is redacted.
impl fmt::Debug for Tokens {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Tokens { <redacted> }")
    }
}

/// The stored credential of one `ctrader` account (50.1).
#[derive(Clone, PartialEq, Eq)]
pub struct Credentials {
    pub client_id: String,
    pub client_secret: String,
    pub tokens: Tokens,
    pub environment: Env,
    /// `traderLogin` of the account to use; absent takes the first visible one.
    pub login: Option<String>,
    /// `ctidTraderAccountId`, once a test has picked it.
    pub account_id: Option<i64>,
    /// Unix seconds the access token stops working, from `expiresIn`.
    pub expires_at: Option<i64>,
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credentials")
            .field("environment", &self.environment)
            .field("login", &self.login)
            .field("account_id", &self.account_id)
            .field("expires_at", &self.expires_at)
            .field("client_id", &"<redacted>")
            .field("client_secret", &"<redacted>")
            .field("tokens", &self.tokens)
            .finish()
    }
}

fn text(fields: &Map<String, Value>, key: &str) -> Option<String> {
    fields
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn integer(fields: &Map<String, Value>, key: &str) -> Option<i64> {
    fields.get(key).and_then(|value| {
        value
            .as_i64()
            .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
    })
}

impl Credentials {
    /// Read the field object the account store holds. Both `secret` (the name
    /// the roadmap uses) and `client_secret` are accepted; the registry's
    /// field list uses the latter.
    pub fn from_fields(fields: &Map<String, Value>) -> Result<Self, String> {
        let client_id = text(fields, "client_id").ok_or("`client_id` is required")?;
        let client_secret = text(fields, "client_secret")
            .or_else(|| text(fields, "secret"))
            .ok_or("`client_secret` is required")?;
        let access_token = text(fields, "access_token").unwrap_or_default();
        let refresh_token = text(fields, "refresh_token").unwrap_or_default();
        if access_token.is_empty() && refresh_token.is_empty() {
            return Err("the account needs an access token or a refresh token".to_owned());
        }
        let environment = text(fields, "environment")
            .as_deref()
            .and_then(Env::parse)
            .ok_or("`environment` must be demo or live")?;
        Ok(Self {
            client_id,
            client_secret,
            tokens: Tokens {
                access_token,
                refresh_token,
            },
            environment,
            login: text(fields, "login"),
            account_id: integer(fields, "account_id"),
            expires_at: integer(fields, "expires_at"),
        })
    }

    /// The same object, back into the secret store. `last_ok` is kept as the
    /// caller wrote it; this only rewrites what the handshake changed.
    pub fn to_fields(&self, last_ok: Option<i64>) -> Map<String, Value> {
        let mut fields = Map::new();
        fields.insert("client_id".to_owned(), json!(self.client_id));
        fields.insert("client_secret".to_owned(), json!(self.client_secret));
        fields.insert("access_token".to_owned(), json!(self.tokens.access_token));
        fields.insert("refresh_token".to_owned(), json!(self.tokens.refresh_token));
        fields.insert("environment".to_owned(), json!(self.environment.as_str()));
        if let Some(login) = &self.login {
            fields.insert("login".to_owned(), json!(login));
        }
        if let Some(account_id) = self.account_id {
            fields.insert("account_id".to_owned(), json!(account_id));
        }
        if let Some(expires_at) = self.expires_at {
            fields.insert("expires_at".to_owned(), json!(expires_at));
        }
        if let Some(last_ok) = last_ok {
            fields.insert("last_ok".to_owned(), json!(last_ok));
        }
        fields
    }

    /// The first-run seed: the variables are used only when no `ctrader`
    /// account row exists (50.1).
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Option<Self> {
        let get = |key: &str| lookup(key).filter(|value| !value.is_empty());
        let client_id = get("OCD_CTRADER_CLIENT_ID")?;
        let client_secret = get("OCD_CTRADER_SECRET")?;
        let access_token = get("OCD_CTRADER_ACCESS_TOKEN")?;
        let mut fields = Map::new();
        fields.insert("client_id".to_owned(), json!(client_id));
        fields.insert("client_secret".to_owned(), json!(client_secret));
        fields.insert("access_token".to_owned(), json!(access_token));
        if let Some(value) = get("OCD_CTRADER_REFRESH_TOKEN") {
            fields.insert("refresh_token".to_owned(), json!(value));
        }
        if let Some(value) = get("OCD_CTRADER_ACCOUNT_LOGIN") {
            fields.insert("login".to_owned(), json!(value));
        }
        fields.insert(
            "environment".to_owned(),
            json!(get("OCD_CTRADER_ENV").unwrap_or_else(|| "demo".to_owned())),
        );
        if let Some(value) = get("OCD_CTRADER_ACCOUNT_ID") {
            fields.insert("account_id".to_owned(), json!(value));
        }
        Self::from_fields(&fields).ok()
    }

    /// The oldest instant a proactive refresh starts: 80 % of the token's life
    /// (docs/CTRADER.md → token refresh).
    pub fn refresh_due(&self, now: i64) -> bool {
        self.expires_at
            .is_some_and(|expires_at| expires_at - now <= 2_628_000 / 5)
    }
}

pub const DEFAULT_SYMBOLS: [&str; 5] = ["EURUSD", "GBPUSD", "USDJPY", "XAUUSD", "US500"];

/// [`DEFAULT_SYMBOLS`] as terminal ids: the feed watches these before any tab
/// asks, and a bare `EURUSD` would resolve to OANDA's.
pub fn default_watchlist() -> Vec<String> {
    DEFAULT_SYMBOLS
        .iter()
        .map(|name| {
            VenueSymbol {
                source: SourceId::Ctrader,
                symbol: (*name).to_owned(),
            }
            .format()
        })
        .collect()
}

/// Called with the fresh pair, before it is used.
pub type SaveTokens = std::sync::Arc<
    dyn Fn(
            Tokens,
            Option<i64>,
        )
            -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send>>
        + Send
        + Sync,
>;

/// What the row says when the refresh token is dead: the owner must
/// re-authorize, and no task retries (docs/CTRADER.md → refresh).
pub const REAUTHORIZE_STATUS: &str = "ctrader token expired, re-authorize";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The socket could not be opened or died.
    Socket(String),
    /// `2142`/`50`: the server answered with an error code.
    Refused { code: String, description: String },
    /// The token cannot see the configured login.
    NoAccount(String),
    /// Nothing came back in time.
    Timeout(&'static str),
    /// The stored credential is not usable.
    BadCredential(String),
    /// The refresh token was refused: only the owner can fix this by
    /// re-authorizing, so the feed must stop instead of retrying.
    Reauthorize(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Socket(reason) => write!(f, "cTrader socket: {reason}"),
            Self::Refused { code, description } if description.is_empty() => {
                write!(f, "cTrader refused: {code}")
            }
            Self::Refused { code, description } => {
                write!(f, "cTrader refused: {code}: {description}")
            }
            Self::NoAccount(login) => write!(f, "the token cannot see account {login}"),
            Self::Timeout(what) => write!(f, "cTrader: no {what} in time"),
            Self::BadCredential(why) => write!(f, "the cTrader credential is unusable: {why}"),
            Self::Reauthorize(why) => write!(f, "{REAUTHORIZE_STATUS} ({why})"),
        }
    }
}

impl std::error::Error for Error {}

impl Error {
    /// `CH_ACCESS_TOKEN_INVALID` and the other token codes: refresh, do not
    /// reconnect.
    pub fn is_token_expired(&self) -> bool {
        matches!(self, Self::Refused { code, .. } if code.contains("TOKEN"))
    }

    /// The refresh token is dead: stop and ask the owner, do not retry.
    pub fn is_reauthorize(&self) -> bool {
        matches!(self, Self::Reauthorize(_))
    }

    pub fn is_rate_limited(&self) -> bool {
        matches!(self, Self::Refused { code, .. } if code == "BLOCKED_PAYLOAD_TYPE")
    }
}

/// One text-frame connection: request/response, skipping events in between.
pub struct Connection {
    socket: tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    sequence: u64,
}

impl Connection {
    pub async fn open(url: &str, route: &crate::net::Route) -> Result<Self, Error> {
        let socket = route.websocket(url).await.map_err(Error::Socket)?;
        Ok(Self {
            socket,
            sequence: 0,
        })
    }

    pub async fn send(&mut self, payload_type: u16, payload: Value) -> Result<String, Error> {
        self.sequence += 1;
        let client_msg_id = format!("ocd-{}", self.sequence);
        let envelope = json!({
            "clientMsgId": client_msg_id,
            "payloadType": payload_type,
            "payload": payload,
        });
        self.socket
            .send(Message::Text(envelope.to_string().into()))
            .await
            .map_err(|error| Error::Socket(error.to_string()))?;
        Ok(client_msg_id)
    }

    async fn next_message(&mut self) -> Result<Value, Error> {
        loop {
            let message = tokio::time::timeout(REQUEST_TIMEOUT, self.socket.next())
                .await
                .map_err(|_| Error::Timeout("message"))?
                .ok_or_else(|| Error::Socket("the socket closed".to_owned()))?
                .map_err(|error| Error::Socket(error.to_string()))?;
            match message {
                Message::Text(text) => {
                    if let Ok(value) = serde_json::from_str::<Value>(&text) {
                        return Ok(value);
                    }
                }
                Message::Binary(bytes) => {
                    if let Ok(value) = serde_json::from_slice::<Value>(&bytes) {
                        return Ok(value);
                    }
                }
                Message::Close(_) => {
                    return Err(Error::Socket("the server closed the socket".to_owned()))
                }
                _ => continue,
            }
        }
    }

    /// The next unsolicited frame: a spot event, an error, a token
    /// invalidation. Heartbeats are skipped; a request/response pair must go
    /// through [`Connection::request`] instead.
    pub async fn next_event(&mut self) -> Result<(u16, Value), Error> {
        loop {
            let message = self.next_message().await?;
            let Some(kind) = message.get("payloadType").and_then(Value::as_u64) else {
                continue;
            };
            let kind = kind as u16;
            if kind == payload::HEARTBEAT {
                continue;
            }
            return Ok((kind, message.get("payload").cloned().unwrap_or(json!({}))));
        }
    }

    /// Send a request and wait for its response, skipping heartbeats and
    /// events. An error message is raised as [`Error::Refused`].
    pub async fn request(
        &mut self,
        payload_type: u16,
        expect: u16,
        payload: Value,
    ) -> Result<Value, Error> {
        let client_msg_id = self.send(payload_type, payload).await?;
        loop {
            let message = self.next_message().await?;
            let kind = message
                .get("payloadType")
                .and_then(Value::as_u64)
                .unwrap_or(0) as u16;
            let mine =
                message.get("clientMsgId").and_then(Value::as_str) == Some(client_msg_id.as_str());
            if kind == payload::ERROR_PLATFORM || kind == payload::ERROR {
                let body = message.get("payload").cloned().unwrap_or(Value::Null);
                let code = body
                    .get("errorCode")
                    .and_then(Value::as_str)
                    .unwrap_or("UNKNOWN_ERROR")
                    .to_owned();
                let description = body
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                return Err(Error::Refused { code, description });
            }
            if kind == payload::HEARTBEAT || !mine {
                continue;
            }
            if kind != expect {
                return Err(Error::Refused {
                    code: "UNEXPECTED_RESPONSE".to_owned(),
                    description: format!("wanted {expect}, got {kind}"),
                });
            }
            return Ok(message.get("payload").cloned().unwrap_or(json!({})));
        }
    }

    /// One execution message (`2106`/`2108`/`2109`/`2110`/`2111`). The venue
    /// answers with an execution event (`2126`) or an order error (`2132`)
    /// instead of a `_RES`, and not necessarily under our `clientMsgId`, so the
    /// answer is read by [`Connection::next_execution`].
    pub async fn send_execution(&mut self, payload_type: u16, body: Value) -> Result<(), Error> {
        self.send(payload_type, body).await.map(|_| ())
    }

    /// The next execution frame that answers *this* request. The venue pushes
    /// events nobody asked for (a swap, a deposit, a stop-out, another order on
    /// the same account), so a frame is taken only when it names the id we just
    /// sent; an accepted order is a step on the way to the event that matters.
    ///
    /// The timeout covers the whole wait, not one frame: a venue that only
    /// sends heartbeats must not pin the caller forever.
    pub async fn next_execution(&mut self, expect: Expect<'_>) -> Result<Value, Error> {
        tokio::time::timeout(REQUEST_TIMEOUT, async {
            // The order id the venue accepted on this connection: a terminal
            // frame that leaves `clientOrderId` off must name it.
            let mut accepted: Option<i64> = None;
            loop {
                let message = self.next_message().await?;
                let kind = message
                    .get("payloadType")
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as u16;
                let answer = message.get("payload").cloned().unwrap_or(json!({}));
                match kind {
                    payload::EXECUTION_EVENT => {
                        let execution = answer
                            .get("executionType")
                            .and_then(Value::as_i64)
                            .unwrap_or(0);
                        if !is_order_event(execution) {
                            continue;
                        }
                        if execution == EXECUTION_ACCEPTED {
                            if !expect.matches(&answer, accepted) {
                                continue;
                            }
                            if expect.accepted_is_final {
                                return Ok(answer);
                            }
                            accepted = accepted.or_else(|| {
                                answer
                                    .get("order")
                                    .and_then(|order| order.get("orderId"))
                                    .and_then(Value::as_i64)
                            });
                            continue;
                        }
                        if !expect.matches(&answer, accepted) {
                            continue;
                        }
                        return Ok(answer);
                    }
                    // `2132` is sent for the request on this connection, and
                    // this connection carries exactly one.
                    payload::ORDER_ERROR => {
                        return Err(Error::Refused {
                            code: answer
                                .get("errorCode")
                                .and_then(Value::as_str)
                                .unwrap_or("UNKNOWN_ERROR")
                                .to_owned(),
                            description: answer
                                .get("description")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_owned(),
                        })
                    }
                    payload::ERROR | payload::ERROR_PLATFORM => {
                        return Err(Error::Refused {
                            code: answer
                                .get("errorCode")
                                .and_then(Value::as_str)
                                .unwrap_or("UNKNOWN_ERROR")
                                .to_owned(),
                            description: answer
                                .get("description")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_owned(),
                        })
                    }
                    // A heartbeat or an event of another subscription is not
                    // the answer to an order.
                    _ => continue,
                }
            }
        })
        .await
        .map_err(|_| Error::Timeout("the venue did not answer the order"))?
    }

    /// `51 ProtoHeartbeatEvent`, empty payload: keeps the proxy from dropping
    /// an otherwise idle socket.
    pub async fn send_heartbeat(&mut self) -> Result<(), Error> {
        self.send(payload::HEARTBEAT, json!({})).await.map(|_| ())
    }

    pub async fn close(mut self) {
        let _ = self.socket.close(None).await;
    }
}

/// Prices on the wire are fixed-point in 1/100000 of a price unit
/// (docs/CTRADER.md → price scaling).
pub const PRICE_SCALE: f64 = 100_000.0;

/// One line of `2115` joined with its `2117` entity: what the terminal needs
/// to name the symbol, scale a price and size a lot.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SymbolInfo {
    pub symbol_id: i64,
    /// The venue's own spelling, `EUR/USD`.
    pub name: String,
    /// Price digits; the tick size is `10^-digits`.
    pub digits: u32,
    /// `lotSize` in cents, as the venue sends it.
    pub lot_size: i64,
    /// `minVolume`, `maxVolume` and `stepVolume`, in the same cents as
    /// `lot_size`. Zero means the venue left the field out (57.3).
    pub min_volume: i64,
    pub max_volume: i64,
    pub step_volume: i64,
    /// The closest a stop (`slDistance`) and a take (`tpDistance`) may sit to
    /// the entry, in the unit `distance_is_percent` names.
    pub sl_distance: f64,
    pub tp_distance: f64,
    /// `distanceSetIn` said `SYMBOL_DISTANCE_IN_PERCENTAGE`.
    pub distance_is_percent: bool,
    pub swap_long: f64,
    pub swap_short: f64,
    /// `swapRollover3Days`: the day the charge triples, 1 = Monday.
    pub rollover3_days: i64,
    /// Trading intervals, seconds from Sunday 00:00 in `schedule_time_zone`.
    pub schedule: Vec<(i64, i64)>,
    pub schedule_time_zone: String,
    /// The broker's holidays for this symbol.
    pub holidays: Vec<Holiday>,
}

/// One `ProtoOAHoliday`: the day, and the window inside it, if any.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Holiday {
    pub name: String,
    /// Days since 1970-01-01, as the venue sends it (`holidayDate`).
    pub day: i64,
    /// Seconds from that day's 00:00, when the venue narrowed the window.
    pub start_second: Option<i64>,
    pub end_second: Option<i64>,
    pub recurring: bool,
}

impl SymbolInfo {
    /// `EUR/USD` → `EURUSD`: the terminal id and OANDA's spelling.
    pub fn native(&self) -> String {
        self.name.replace(['/', ' '], "").to_ascii_uppercase()
    }

    /// The lot grid and the stop distance this venue uses, resolved to the
    /// terminal's own units (57.3). A field the venue did not send stays at the
    /// terminal's default.
    pub fn lot_rules(&self) -> oc_core::sizing::LotRules {
        let per_lot = |cents: i64| {
            if self.lot_size > 0 && cents > 0 {
                cents as f64 / self.lot_size as f64
            } else {
                0.0
            }
        };
        oc_core::sizing::LotRules {
            lot_step: per_lot(self.step_volume),
            min_lot: per_lot(self.min_volume),
            max_lot: per_lot(self.max_volume),
            // A distance in percent needs the price, which this row does not
            // carry: it stays unknown rather than guessed.
            min_stop: if self.distance_is_percent {
                0.0
            } else {
                price_distance(self.sl_distance.max(self.tp_distance), self.digits)
            },
        }
        .resolved()
    }
}

/// A `slDistance` in points as a price: one point is the last digit.
pub fn price_distance(points: f64, digits: u32) -> f64 {
    if points <= 0.0 {
        return 0.0;
    }
    points / 10_f64.powi(digits as i32)
}

fn json_array<'a>(body: &'a Value, key: &str) -> &'a [Value] {
    body.get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

/// `2115` (light symbols: name, enabled) joined with `2117` (full entity:
/// digits, lot size). A symbol missing from `2117` keeps five digits, which is
/// the FX default, rather than disappearing from the list.
pub fn parse_symbols(light: &Value, full: &Value) -> Vec<SymbolInfo> {
    let mut details: HashMap<i64, &Value> = HashMap::new();
    for symbol in json_array(full, "symbol") {
        let Some(id) = symbol.get("symbolId").and_then(Value::as_i64) else {
            continue;
        };
        details.insert(id, symbol);
    }
    json_array(light, "symbol")
        .iter()
        .filter_map(|symbol| {
            let id = symbol.get("symbolId").and_then(Value::as_i64)?;
            if !symbol
                .get("enabled")
                .and_then(Value::as_bool)
                .unwrap_or(true)
            {
                return None;
            }
            let name = symbol
                .get("symbolName")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim()
                .to_owned();
            if name.is_empty() {
                return None;
            }
            let entity = details.get(&id).copied().unwrap_or(&Value::Null);
            // `2117` is the full entity; a symbol missing from it keeps the FX
            // default rather than disappearing (31.3).
            Some(SymbolInfo {
                digits: entity.get("digits").and_then(Value::as_u64).unwrap_or(5) as u32,
                lot_size: entity.get("lotSize").and_then(Value::as_i64).unwrap_or(0),
                min_volume: entity.get("minVolume").and_then(Value::as_i64).unwrap_or(0),
                max_volume: entity.get("maxVolume").and_then(Value::as_i64).unwrap_or(0),
                step_volume: entity
                    .get("stepVolume")
                    .and_then(Value::as_i64)
                    .unwrap_or(0),
                sl_distance: entity
                    .get("slDistance")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0),
                tp_distance: entity
                    .get("tpDistance")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0),
                distance_is_percent: entity.get("distanceSetIn").and_then(Value::as_i64)
                    == Some(DISTANCE_IN_PERCENTAGE),
                swap_long: entity
                    .get("swapLong")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0),
                swap_short: entity
                    .get("swapShort")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0),
                rollover3_days: entity
                    .get("swapRollover3Days")
                    .and_then(Value::as_i64)
                    .unwrap_or(1),
                schedule: json_array(entity, "schedule")
                    .iter()
                    .filter_map(|interval| {
                        Some((
                            interval.get("startSecond")?.as_i64()?,
                            interval.get("endSecond")?.as_i64()?,
                        ))
                    })
                    .collect(),
                schedule_time_zone: entity
                    .get("scheduleTimeZone")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                holidays: json_array(entity, "holiday")
                    .iter()
                    .filter_map(|day| {
                        Some(Holiday {
                            name: day.get("name")?.as_str()?.to_owned(),
                            day: day.get("holidayDate")?.as_i64()?,
                            start_second: day.get("startSecond").and_then(Value::as_i64),
                            end_second: day.get("endSecond").and_then(Value::as_i64),
                            recurring: day
                                .get("isRecurring")
                                .and_then(Value::as_bool)
                                .unwrap_or(false),
                        })
                    })
                    .collect(),
                symbol_id: id,
                name,
            })
        })
        .collect()
}

/// `ProtoOATrendbar`: the prices are stored relative to the low, the volume is
/// a tick count and the timestamp is the bar's open in minutes.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Trendbar {
    pub low: i64,
    #[serde(default)]
    pub delta_open: i64,
    #[serde(default)]
    pub delta_close: i64,
    #[serde(default)]
    pub delta_high: i64,
    #[serde(default)]
    pub volume: i64,
    pub utc_timestamp_in_minutes: i64,
}

/// Round to the symbol's digits, so a 5-digit price is `1.23456` and not
/// `1.2345600000000001` next to OANDA's value (31.5).
pub fn round_to(value: f64, digits: u32) -> f64 {
    let scale = 10_f64.powi(digits as i32);
    (value * scale).round() / scale
}

impl Trendbar {
    pub fn to_candle(&self, digits: u32) -> Candle {
        let price = |delta: i64| round_to((self.low + delta) as f64 / PRICE_SCALE, digits);
        Candle {
            time: self.utc_timestamp_in_minutes * 60,
            open: price(self.delta_open),
            high: price(self.delta_high),
            low: price(0),
            close: price(self.delta_close),
            volume: self.volume,
        }
    }
}

/// Tick size as an exact decimal: parse `1e-5` instead of computing
/// `10 ** -5`, which is what the JS side does for the same reason.
pub fn tick_size(digits: u32) -> f64 {
    format!("1e-{digits}").parse().unwrap_or(0.0)
}

/// The category the terminal groups a symbol under, in OANDA's words.
fn category_of(native: &str) -> &'static str {
    if ["XAU", "XAG", "XPT", "XPD"]
        .iter()
        .any(|prefix| native.starts_with(prefix))
    {
        "METALS"
    } else if native.len() == 6 && native.chars().all(|c| c.is_ascii_alphabetic()) {
        "FOREX"
    } else if ["US500", "US30", "NAS100", "DE40", "UK100", "JP225"]
        .iter()
        .any(|index| native.starts_with(index))
    {
        "INDICES"
    } else {
        "COMMODITIES"
    }
}

/// `Instrument` → the terminal's `Symbol` for one cTrader entity: the id is
/// `ctrader:EURUSD`, the tick size comes from `digits` (31.3).
pub fn symbol_of(info: &SymbolInfo) -> Symbol {
    let native = info.native();
    let tick = tick_size(info.digits);
    let rules = info.lot_rules();
    let category = category_of(&native).to_owned();
    let rollover_anchor = Anchor::for_symbol(&category, Some("ctrader"));
    Symbol {
        id: format!("ctrader:{native}"),
        name: native.clone(),
        display_name: Some(info.name.clone()),
        category,
        // `lotSize` is in cents; a missing one is the FX contract.
        contract_size: if info.lot_size > 0 {
            info.lot_size as f64 / 100.0
        } else {
            100_000.0
        },
        tick_size: tick,
        tick_value: tick,
        margin_percent: 0.0,
        max_leverage: 0.0,
        commission: 0.0,
        swap_long: 0.0,
        swap_short: 0.0,
        trading_hours_start: None,
        trading_hours_end: None,
        is_active: true,
        source: "ctrader".to_owned(),
        market: "fx".to_owned(),
        rollover_anchor,
        lot_step: rules.lot_step,
        min_lot: rules.min_lot,
        max_lot: rules.max_lot,
        min_stop: rules.min_stop,
    }
}

/// The whole list, sorted by id, the way `/api/symbols` serves it.
pub fn symbols_of(list: &[SymbolInfo]) -> Vec<Symbol> {
    let mut symbols: Vec<Symbol> = list.iter().map(symbol_of).collect();
    symbols.sort_by(|a, b| a.id.cmp(&b.id));
    symbols
}

/// The instrument one symbol serves, for `Interest` and the instrument list.
pub fn instrument_of(info: &SymbolInfo) -> Instrument {
    let native = info.native();
    let market_hours = (!info.schedule.is_empty()).then(|| oc_core::broker::MarketHours {
        schedule: info.schedule.clone(),
        timezone: info.schedule_time_zone.clone(),
        holidays: info
            .holidays
            .iter()
            .map(|holiday| oc_core::broker::MarketHoliday {
                day: holiday.day,
                start_second: holiday.start_second,
                end_second: holiday.end_second,
                recurring: holiday.recurring,
            })
            .collect(),
    });
    Instrument {
        market_hours,
        name: native,
        kind: category_of(&info.native()).to_owned(),
        display_name: info.name.clone(),
        display_precision: info.digits,
        quote_currency: String::new(),
        margin_rate: 0.0,
    }
}

/// Chart timeframe → `ProtoOATrendbarPeriod` name. Only periods cTrader has:
/// no seconds, no `2h`, `3h`, `8h` (docs/CTRADER.md → timeframes).
pub fn period(timeframe: &str) -> Option<&'static str> {
    Some(match timeframe {
        "1m" | "M1" => "M1",
        "2m" | "M2" => "M2",
        "3m" | "M3" => "M3",
        "4m" | "M4" => "M4",
        "5m" | "M5" => "M5",
        "10m" | "M10" => "M10",
        "15m" | "M15" => "M15",
        "30m" | "M30" => "M30",
        "1h" | "H1" => "H1",
        "4h" | "H4" => "H4",
        "12h" | "H12" => "H12",
        "1d" | "D" | "D1" => "D1",
        "1w" | "W" | "W1" => "W1",
        "1M" | "MN1" => "MN1",
        _ => return None,
    })
}

/// How long one bar of this timeframe covers, in minutes. A `limit`-only
/// request (the smoke check, a script) needs a window: 24 hours used to give
/// 23 H1 bars instead of the 100 asked for (31.5).
pub fn timeframe_minutes(timeframe: &str) -> Option<i64> {
    let name = period(timeframe)?;
    Some(match name {
        "M1" => 1,
        "M2" => 2,
        "M3" => 3,
        "M4" => 4,
        "M5" => 5,
        "M10" => 10,
        "M15" => 15,
        "M30" => 30,
        "H1" => 60,
        "H4" => 240,
        "H12" => 720,
        "D1" => 1440,
        "W1" => 10_080,
        _ => 43_200,
    })
}

/// The chart ids this venue serves, for the unknown-timeframe error (26.8).
pub const TIMEFRAMES: [&str; 14] = [
    "1m", "2m", "3m", "4m", "5m", "10m", "15m", "30m", "1h", "4h", "12h", "1d", "1w", "1M",
];

/// The largest `toTimestamp` the request may carry (19 Jan 2038).
const MAX_TO_MS: i64 = 2_147_483_646_000;

/// `2131 ProtoOASpotEvent` carries only the sides that changed, so a delta is
/// merged with the last quote of that symbol. A trendbar-only event changes no
/// price and repeats the quote; a symbol with one side known has no tick yet.
#[derive(Default)]
pub struct SpotMerger {
    /// symbol id → (bid, ask, seconds); `NaN` until that side was seen.
    quotes: HashMap<i64, (f64, f64, i64)>,
}

impl SpotMerger {
    pub fn merge(&mut self, payload: &Value) -> Option<(i64, f64, f64, i64)> {
        let symbol_id = payload.get("symbolId").and_then(Value::as_i64)?;
        let price = |key: &str| {
            payload
                .get(key)
                .and_then(Value::as_f64)
                .map(|raw| raw / PRICE_SCALE)
        };
        let entry = self
            .quotes
            .entry(symbol_id)
            .or_insert((f64::NAN, f64::NAN, 0));
        if let Some(bid) = price("bid") {
            entry.0 = bid;
        }
        if let Some(ask) = price("ask") {
            entry.1 = ask;
        }
        if let Some(ms) = payload.get("timestamp").and_then(Value::as_i64) {
            entry.2 = ms / 1000;
        }
        if entry.0.is_nan() || entry.1.is_nan() {
            return None;
        }
        let ts = if entry.2 == 0 {
            crate::now_seconds()
        } else {
            entry.2
        };
        Some((symbol_id, entry.0, entry.1, ts))
    }
}

/// What the terminal needs from cTrader: instruments, candles and the spots
/// stream (docs/CTRADER.md → messages).
pub struct CtraderSource {
    credentials: Credentials,
    url: String,
    /// Writes a refreshed pair back into the row before it is used.
    save: Option<SaveTokens>,
    /// The control channel of the running feed, for an in-place symbol change
    /// (50.9). `None` before the first connect, or while disconnected.
    live: Arc<Mutex<Option<tokio::sync::mpsc::Sender<Vec<String>>>>>,
    /// Where the feed leaves from (66.2).
    route: crate::net::Route,
}

impl CtraderSource {
    /// `url` is the environment's endpoint; tests pass their fake server.
    pub fn new(credentials: Credentials, url: impl Into<String>) -> Self {
        Self {
            credentials,
            url: url.into(),
            save: None,
            live: Arc::default(),
            route: crate::net::Route::direct(),
        }
    }

    pub fn with_save(mut self, save: SaveTokens) -> Self {
        self.save = Some(save);
        self
    }

    /// The proxy row behind this venue (66.2).
    pub fn with_route(mut self, route: crate::net::Route) -> Self {
        self.route = route;
        self
    }
}

impl MarketSource for CtraderSource {
    fn id(&self) -> SourceId {
        SourceId::Ctrader
    }

    fn instruments(&self) -> BoxFuture<Result<Vec<Instrument>, String>> {
        let (url, credentials, save, route) = (
            self.url.clone(),
            self.credentials.clone(),
            self.save.clone(),
            self.route.clone(),
        );
        Box::pin(async move {
            let mut session = authorize(&url, &credentials, save, &route)
                .await
                .map_err(|error| error.to_string())?;
            let list = session
                .load_symbols()
                .await
                .map_err(|error| error.to_string())?;
            Ok(list.iter().map(instrument_of).collect())
        })
    }

    fn symbols(&self, instruments: &[Instrument]) -> Vec<Symbol> {
        // The list carries the venue's digits; the id is rebuilt from the name
        // (`ctrader:EURUSD`), which is what `set_source_instruments` stored.
        let list: Vec<SymbolInfo> = instruments
            .iter()
            .map(|instrument| SymbolInfo {
                name: instrument.name.clone(),
                digits: instrument.display_precision,
                ..SymbolInfo::default()
            })
            .collect();
        symbols_of(&list)
    }

    fn accepts(&self, timeframe: &str) -> bool {
        period(timeframe).is_some()
    }

    fn timeframes(&self) -> Vec<&'static str> {
        TIMEFRAMES.to_vec()
    }

    fn candles(&self, request: CandleRequest) -> BoxFuture<Result<Vec<Candle>, String>> {
        let (url, credentials, save, route) = (
            self.url.clone(),
            self.credentials.clone(),
            self.save.clone(),
            self.route.clone(),
        );
        Box::pin(async move {
            let mut session = authorize(&url, &credentials, save, &route)
                .await
                .map_err(|error| error.to_string())?;
            session
                .load_symbols()
                .await
                .map_err(|error| error.to_string())?;
            let wanted = request
                .instrument
                .replace(['/', ' '], "")
                .to_ascii_uppercase();
            let info = session
                .symbol(&wanted)
                .ok_or_else(|| format!("cTrader does not list {wanted}"))?;
            let to_ms = request.to_ms.unwrap_or_else(|| crate::now_seconds() * 1000);
            let limit = request.limit.unwrap_or(500);
            let minutes = timeframe_minutes(&request.timeframe).unwrap_or(60);
            let from_ms = request
                .from_ms
                .unwrap_or(to_ms - limit as i64 * minutes * 60_000);
            session
                .trendbars(
                    info.symbol_id,
                    info.digits,
                    &request.timeframe,
                    from_ms,
                    to_ms,
                    limit,
                )
                .await
                .map_err(|error| error.to_string())
        })
    }

    fn stream(&self, symbols: Vec<String>) -> BoxFuture<Result<LineFeed, String>> {
        let (url, credentials, save, live, route) = (
            self.url.clone(),
            self.credentials.clone(),
            self.save.clone(),
            self.live.clone(),
            self.route.clone(),
        );
        Box::pin(async move { spots(&url, &credentials, save, &symbols, live, &route).await })
    }
}

impl PriceSource for CtraderSource {
    fn id(&self) -> SourceId {
        SourceId::Ctrader
    }

    fn name(&self) -> &'static str {
        "cTrader"
    }

    fn parse(&self, line: &str) -> Option<Tick> {
        // The pump normalizes a spot into the shape OANDA's line has, so the
        // supervisor parses one format for every venue.
        let value: Value = serde_json::from_str(line).ok()?;
        Some(Tick {
            instrument: value.get("instrument")?.as_str()?.to_owned(),
            bid: value.get("bid")?.as_f64()?,
            ask: value.get("ask")?.as_f64()?,
            ts: value
                .get("ts")
                .and_then(Value::as_i64)
                .unwrap_or_else(crate::now_seconds),
        })
    }

    fn connect(&self, symbols: Vec<String>) -> BoxFuture<Result<LineFeed, String>> {
        self.stream(symbols)
    }

    fn fatal(&self, error: &str) -> Option<&'static str> {
        crate::sources::fatal_status(error)
    }

    fn resubscribe(&self, instruments: Vec<String>) -> Option<BoxFuture<Result<(), String>>> {
        let sender = self.live.lock().ok()?.clone()?;
        Some(Box::pin(async move {
            sender
                .send(instruments)
                .await
                .map_err(|_| "the cTrader feed is not subscribed".to_owned())
        }))
    }
}

/// Authorize, subscribe to the wanted symbols and pump `2131` events into
/// lines the supervisor already understands. `live` publishes the control
/// channel a running feed reads for an in-place symbol change (50.9).
async fn spots(
    url: &str,
    credentials: &Credentials,
    save: Option<SaveTokens>,
    wanted: &[String],
    live: Arc<Mutex<Option<tokio::sync::mpsc::Sender<Vec<String>>>>>,
    route: &crate::net::Route,
) -> Result<LineFeed, String> {
    let mut session = authorize(url, credentials, save, route)
        .await
        .map_err(|error| error.to_string())?;
    session
        .load_symbols()
        .await
        .map_err(|error| error.to_string())?;
    let mut ids = Vec::new();
    for native in wanted {
        match session.symbol(native) {
            Some(info) => ids.push(info.symbol_id),
            None => tracing::warn!(symbol = %native, "cTrader does not list this symbol"),
        }
    }
    if ids.is_empty() {
        return Err("cTrader lists none of the wanted symbols".to_owned());
    }
    session
        .subscribe_spots(&ids)
        .await
        .map_err(|error| error.to_string())?;

    let (control, mut commands) = tokio::sync::mpsc::channel::<Vec<String>>(8);
    if let Ok(mut slot) = live.lock() {
        *slot = Some(control);
    }

    let (sender, receiver) = tokio::sync::mpsc::channel(256);
    tokio::spawn(async move {
        let mut connection = session.connection;
        let account = session.account.ctid_trader_account_id;
        // Every listed symbol, so a re-added one maps back to its id; ticks
        // carry only ids.
        let by_id: HashMap<i64, String> = session
            .symbols
            .iter()
            .map(|(id, info)| (*id, info.native()))
            .collect();
        let by_name: HashMap<String, i64> = session
            .names
            .iter()
            .map(|(name, info)| (name.clone(), info.symbol_id))
            .collect();
        let mut subscribed: HashSet<i64> = ids.iter().copied().collect();
        let mut merger = SpotMerger::default();
        let mut heartbeat = tokio::time::interval(HEARTBEAT_EVERY);
        loop {
            tokio::select! {
                _ = heartbeat.tick() => {
                    if let Err(error) = connection.send_heartbeat().await {
                        let _ = sender.send(Err(error.to_string())).await;
                        return;
                    }
                }
                command = commands.recv() => {
                    let Some(wanted) = command else {
                        continue;
                    };
                    let mut next = HashSet::new();
                    for native in wanted {
                        match by_name.get(&native.replace(['/', ' '], "").to_ascii_uppercase()) {
                            Some(id) => {
                                next.insert(*id);
                            }
                            None => tracing::warn!(symbol = %native, "cTrader does not list this symbol"),
                        }
                    }
                    let added: Vec<i64> = next.difference(&subscribed).copied().collect();
                    let removed: Vec<i64> = subscribed.difference(&next).copied().collect();
                    if !removed.is_empty() {
                        let request = json!({
                            "ctidTraderAccountId": account,
                            "symbolId": removed,
                        });
                        if let Err(error) = connection
                            .request(
                                payload::UNSUBSCRIBE_SPOTS,
                                payload::UNSUBSCRIBE_SPOTS_RES,
                                request,
                            )
                            .await
                        {
                            let _ = sender.send(Err(error.to_string())).await;
                            return;
                        }
                    }
                    if !added.is_empty() {
                        let request = json!({
                            "ctidTraderAccountId": account,
                            "symbolId": added,
                            "subscribeToSpotTimestamp": true,
                        });
                        if let Err(error) = connection
                            .request(
                                payload::SUBSCRIBE_SPOTS,
                                payload::SUBSCRIBE_SPOTS_RES,
                                request,
                            )
                            .await
                        {
                            let _ = sender.send(Err(error.to_string())).await;
                            return;
                        }
                    }
                    subscribed = next;
                }
                event = connection.next_event() => {
                    let (kind, body) = match event {
                        Ok(event) => event,
                        Err(error) => {
                            let _ = sender.send(Err(error.to_string())).await;
                            return;
                        }
                    };
                    match kind {
                        payload::SPOT => {
                            let Some((id, bid, ask, ts)) = merger.merge(&body) else {
                                continue;
                            };
                            let Some(native) = by_id.get(&id) else {
                                continue;
                            };
                            let instrument = VenueSymbol {
                                source: SourceId::Ctrader,
                                symbol: native.clone(),
                            }
                            .format();
                            let line = json!({
                                "instrument": instrument,
                                "bid": bid,
                                "ask": ask,
                                "ts": ts,
                            });
                            if sender.send(Ok(line.to_string())).await.is_err() {
                                return;
                            }
                        }
                        payload::ACCOUNTS_INVALIDATED => {
                            // Not a dead credential: the supervisor reconnects
                            // and `authorize` refreshes there, then re-subscribes
                            // (docs/CTRADER.md → heartbeat). Only a refused
                            // refresh is fatal.
                            let _ = sender
                                .send(Err("cTrader: the account session was invalidated (2147)".to_owned()))
                                .await;
                            return;
                        }
                        payload::ERROR | payload::ERROR_PLATFORM => {
                            let code = body
                                .get("errorCode")
                                .and_then(Value::as_str)
                                .unwrap_or("UNKNOWN_ERROR")
                                .to_owned();
                            let description = body
                                .get("description")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_owned();
                            let _ = sender
                                .send(Err(Error::Refused { code, description }.to_string()))
                                .await;
                            return;
                        }
                        _ => {}
                    }
                }
            }
        }
    });
    Ok(receiver)
}

/// One trader account the access token can see (`2150`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TraderAccount {
    pub ctid_trader_account_id: i64,
    #[serde(default)]
    pub is_live: bool,
    #[serde(default)]
    pub trader_login: i64,
    #[serde(default)]
    pub broker_title_short: String,
}

/// A working session: the authenticated connection and the account it chose.
pub struct Session {
    pub connection: Connection,
    pub account: TraderAccount,
    pub accounts: Vec<TraderAccount>,
    pub tokens: Tokens,
    pub expires_at: Option<i64>,
    /// Symbol id → entity, filled by [`Session::load_symbols`].
    pub symbols: HashMap<i64, SymbolInfo>,
    /// `EURUSD` → entity, the same objects.
    pub names: HashMap<String, SymbolInfo>,
}

impl Session {
    /// `2114` + `2117`: every visible symbol with its digits. `2117` takes a
    /// list, so the ids go in chunks instead of one request per symbol.
    pub async fn load_symbols(&mut self) -> Result<Vec<SymbolInfo>, Error> {
        let account = self.account.ctid_trader_account_id;
        let light = self
            .connection
            .request(
                payload::SYMBOLS,
                payload::SYMBOLS_RES,
                json!({ "ctidTraderAccountId": account }),
            )
            .await?;
        let ids: Vec<i64> = json_array(&light, "symbol")
            .iter()
            .filter(|symbol| {
                symbol
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .unwrap_or(true)
            })
            .filter_map(|symbol| symbol.get("symbolId").and_then(Value::as_i64))
            .collect();
        let mut entities: Vec<Value> = Vec::new();
        for chunk in ids.chunks(200) {
            let body = self
                .connection
                .request(
                    payload::SYMBOL_BY_ID,
                    payload::SYMBOL_BY_ID_RES,
                    json!({ "ctidTraderAccountId": account, "symbolId": chunk }),
                )
                .await?;
            entities.extend(json_array(&body, "symbol").iter().cloned());
        }
        let list = parse_symbols(&light, &json!({ "symbol": entities }));
        for info in &list {
            self.symbols.insert(info.symbol_id, info.clone());
            self.names.insert(info.native(), info.clone());
        }
        Ok(list)
    }

    /// `EUR`-case does not matter: the terminal's ids are upper case.
    pub fn symbol(&self, native: &str) -> Option<SymbolInfo> {
        let key = native.replace(['/', ' '], "").to_ascii_uppercase();
        self.names.get(&key).cloned()
    }

    /// `2137` for one symbol, paging backwards from `to` until `from` is
    /// covered (docs/CTRADER.md → timeframes). The bars are trimmed to
    /// `[from, to)` here, because the venue returns whole pages.
    pub async fn trendbars(
        &mut self,
        symbol_id: i64,
        digits: u32,
        timeframe: &str,
        from_ms: i64,
        to_ms: i64,
        count: usize,
    ) -> Result<Vec<Candle>, Error> {
        let period = period(timeframe)
            .ok_or_else(|| Error::BadCredential(format!("cTrader has no {timeframe} bars")))?;
        let from_ms = from_ms.max(0);
        let to_ms = to_ms.min(MAX_TO_MS);
        let chunk = count.clamp(1, 5_000);
        let mut bars: Vec<Candle> = Vec::new();
        let mut cursor = to_ms;
        // ponytail: at most 40 pages; a longer history is a different request.
        for _ in 0..40 {
            let body = self
                .connection
                .request(
                    payload::TRENDBARS,
                    payload::TRENDBARS_RES,
                    json!({
                        "ctidTraderAccountId": self.account.ctid_trader_account_id,
                        "symbolId": symbol_id,
                        "period": period,
                        "fromTimestamp": from_ms,
                        "toTimestamp": cursor,
                        "count": chunk,
                    }),
                )
                .await?;
            let page: Vec<Trendbar> =
                serde_json::from_value(json!(json_array(&body, "trendbar").to_vec()))
                    .unwrap_or_default();
            if page.is_empty() {
                break;
            }
            let oldest = page
                .iter()
                .map(|bar| bar.utc_timestamp_in_minutes)
                .min()
                .unwrap_or(0);
            for bar in &page {
                let candle = bar.to_candle(digits);
                if candle.time * 1000 >= from_ms && candle.time * 1000 < to_ms {
                    bars.push(candle);
                }
            }
            let has_more = body
                .get("hasMore")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if !has_more || oldest * 60_000 <= from_ms {
                break;
            }
            cursor = oldest * 60_000;
        }
        bars.sort_by_key(|bar| bar.time);
        bars.dedup_by_key(|bar| bar.time);
        Ok(bars)
    }

    /// `2127`: ask for the spot events of these symbols, with their timestamp.
    /// The venue answers with the latest price at once, so a closed market
    /// still shows a quote.
    pub async fn subscribe_spots(&mut self, ids: &[i64]) -> Result<Vec<i64>, Error> {
        let body = self
            .connection
            .request(
                payload::SUBSCRIBE_SPOTS,
                payload::SUBSCRIBE_SPOTS_RES,
                json!({
                    "ctidTraderAccountId": self.account.ctid_trader_account_id,
                    "symbolId": ids,
                    "subscribeToSpotTimestamp": true,
                }),
            )
            .await?;
        Ok(json_array(&body, "subscribedSymbolId")
            .iter()
            .filter_map(Value::as_i64)
            .collect())
    }

    /// One heartbeat on the authenticated socket (docs/CTRADER.md → heartbeat).
    pub async fn heartbeat(&mut self) -> Result<(), Error> {
        self.connection.send_heartbeat().await
    }
}

async fn account_list(
    connection: &mut Connection,
    access_token: &str,
) -> Result<Vec<TraderAccount>, Error> {
    let body = connection
        .request(
            payload::ACCOUNT_LIST,
            payload::ACCOUNT_LIST_RES,
            json!({ "accessToken": access_token }),
        )
        .await?;
    Ok(body
        .get("ctidTraderAccount")
        .cloned()
        .map(|list| serde_json::from_value::<Vec<TraderAccount>>(list).unwrap_or_default())
        .unwrap_or_default())
}

/// Handshake + account choice. On `CH_ACCESS_TOKEN_INVALID` the pair is
/// refreshed in protocol, saved through `save`, and used at once.
pub async fn authorize(
    url: &str,
    credentials: &Credentials,
    save: Option<SaveTokens>,
    route: &crate::net::Route,
) -> Result<Session, Error> {
    let mut connection = Connection::open(url, route).await?;
    connection
        .request(
            payload::APP_AUTH,
            payload::APP_AUTH_RES,
            json!({
                "clientId": credentials.client_id,
                "clientSecret": credentials.client_secret,
            }),
        )
        .await?;

    let mut tokens = credentials.tokens.clone();
    let mut expires_at = credentials.expires_at;
    let accounts = match account_list(&mut connection, &tokens.access_token).await {
        Ok(accounts) => accounts,
        Err(error) if error.is_token_expired() => {
            let fresh = renew(&mut connection, &tokens, save.as_ref()).await?;
            tokens = fresh.0;
            expires_at = fresh.1;
            account_list(&mut connection, &tokens.access_token).await?
        }
        Err(error) => return Err(error),
    };
    let account = pick_account(&accounts, credentials)?;

    match account_auth(
        &mut connection,
        account.ctid_trader_account_id,
        &tokens.access_token,
    )
    .await
    {
        Ok(()) => {}
        Err(error) if error.is_token_expired() => {
            let fresh = renew(&mut connection, &tokens, save.as_ref()).await?;
            tokens = fresh.0;
            expires_at = fresh.1;
            account_auth(
                &mut connection,
                account.ctid_trader_account_id,
                &tokens.access_token,
            )
            .await?;
        }
        Err(error) => return Err(error),
    }

    Ok(Session {
        connection,
        account,
        accounts,
        tokens,
        expires_at,
        symbols: HashMap::new(),
        names: HashMap::new(),
    })
}

fn pick_account(
    accounts: &[TraderAccount],
    credentials: &Credentials,
) -> Result<TraderAccount, Error> {
    if let Some(id) = credentials.account_id {
        // A configured account that is not in the list is a stale secret, not
        // an invitation to pick another one: orders would land on the wrong
        // book (70.3 batch C).
        return accounts
            .iter()
            .find(|account| account.ctid_trader_account_id == id)
            .cloned()
            .ok_or_else(|| Error::NoAccount(id.to_string()));
    }
    let env = credentials.environment;
    let want_live = env == Env::Live;
    if let Some(login) = &credentials.login {
        // The login is paired with the host too: a login the token sees in
        // the other environment cannot authorize on this handshake.
        return accounts
            .iter()
            .find(|account| {
                account.trader_login.to_string() == login.trim() && account.is_live == want_live
            })
            .cloned()
            .ok_or_else(|| Error::NoAccount(login.clone()));
    }
    // The handshake host is the environment's, so only an account of that
    // environment may answer it. Falling back to the first account would trade
    // the wrong book on the wrong host (70.21); the account check and the host
    // selection now agree by construction.
    accounts
        .iter()
        .find(|account| account.is_live == want_live)
        .cloned()
        .ok_or_else(|| {
            Error::NoAccount(format!(
                "{}: the token sees no account of this environment",
                match env {
                    Env::Demo => "demo",
                    Env::Live => "live",
                }
            ))
        })
}

async fn account_auth(
    connection: &mut Connection,
    account_id: i64,
    access_token: &str,
) -> Result<(), Error> {
    connection
        .request(
            payload::ACCOUNT_AUTH,
            payload::ACCOUNT_AUTH_RES,
            json!({
                "ctidTraderAccountId": account_id,
                "accessToken": access_token,
            }),
        )
        .await
        .map(|_| ())
}

/// [`refresh`] for the handshake: a refusal means the refresh token is dead,
/// which is the owner's problem (re-authorize), never a retry loop. A socket
/// failure stays a socket failure.
async fn renew(
    connection: &mut Connection,
    tokens: &Tokens,
    save: Option<&SaveTokens>,
) -> Result<(Tokens, Option<i64>), Error> {
    match refresh(connection, tokens, save).await {
        Err(error @ Error::Socket(_)) => Err(error),
        Err(error) => Err(Error::Reauthorize(error.to_string())),
        fresh => fresh,
    }
}

/// `2173` → the new pair and its expiry. Saved before it is returned: the old
/// pair is already dead on the server.
async fn refresh(
    connection: &mut Connection,
    tokens: &Tokens,
    save: Option<&SaveTokens>,
) -> Result<(Tokens, Option<i64>), Error> {
    if tokens.refresh_token.is_empty() {
        return Err(Error::Refused {
            code: "CH_ACCESS_TOKEN_INVALID".to_owned(),
            description: "no refresh token stored; re-authorize the account".to_owned(),
        });
    }
    let body = connection
        .request(
            payload::REFRESH_TOKEN,
            payload::REFRESH_TOKEN_RES,
            json!({ "refreshToken": tokens.refresh_token }),
        )
        .await?;
    let fresh = Tokens {
        access_token: body
            .get("accessToken")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        refresh_token: body
            .get("refreshToken")
            .and_then(Value::as_str)
            .unwrap_or(&tokens.refresh_token)
            .to_owned(),
    };
    if fresh.access_token.is_empty() {
        return Err(Error::Refused {
            code: "REFRESH_FAILED".to_owned(),
            description: "the refresh answered no access token".to_owned(),
        });
    }
    let expires_at = body
        .get("expiresIn")
        .and_then(Value::as_i64)
        .map(|seconds| crate::now_seconds() + seconds);
    if let Some(save) = save {
        save(fresh.clone(), expires_at)
            .await
            .map_err(Error::Socket)?;
    }
    Ok((fresh, expires_at))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_credential_object_round_trips_and_never_debugs_its_secret() {
        let fields = json!({
            "client_id": "app-1",
            "secret": "THE-SECRET",
            "access_token": "THE-TOKEN",
            "refresh_token": "THE-REFRESH",
            "environment": "demo",
            "login": "1001"
        });
        let credentials =
            Credentials::from_fields(fields.as_object().expect("object")).expect("parses");
        assert_eq!(credentials.client_secret, "THE-SECRET");
        assert_eq!(credentials.login.as_deref(), Some("1001"));
        let debug = format!("{credentials:?}");
        assert!(!debug.contains("THE-SECRET"), "{debug}");
        assert!(!debug.contains("THE-TOKEN"), "{debug}");

        let back = credentials.to_fields(Some(11));
        assert_eq!(back["client_secret"], json!("THE-SECRET"));
        assert_eq!(back["last_ok"], json!(11));
    }

    fn demo(live: bool) -> TraderAccount {
        TraderAccount {
            ctid_trader_account_id: if live { 2 } else { 1 },
            is_live: live,
            trader_login: if live { 2002 } else { 1001 },
            broker_title_short: "Broker".to_owned(),
        }
    }

    fn credentials(environment: &str, extra: &str) -> Credentials {
        let fields = json!({
            "client_id": "app-1",
            "client_secret": "secret",
            "access_token": "token",
            "environment": environment,
        });
        let mut fields = fields.as_object().expect("object").clone();
        if !extra.is_empty() {
            fields.insert(
                extra.split('=').next().expect("key").to_owned(),
                json!(extra.split('=').nth(1).expect("value")),
            );
        }
        Credentials::from_fields(&fields).expect("parses")
    }

    /// 70.21: the environment names the handshake host, so the account must be
    /// of that environment; the first account of the list is never a fallback.
    #[test]
    fn a_demo_credential_never_picks_a_live_account() {
        let accounts = vec![demo(true)];
        let error = pick_account(&accounts, &credentials("demo", ""))
            .expect_err("a demo credential cannot trade a live account");
        assert!(
            matches!(error, Error::NoAccount(ref name) if name.contains("demo")),
            "{error:?}"
        );
    }

    /// The same the other way: a live credential with only demo accounts is a
    /// configuration error, not a demo trade on the live host.
    #[test]
    fn a_live_credential_never_picks_a_demo_account() {
        let accounts = vec![demo(false)];
        let error = pick_account(&accounts, &credentials("live", ""))
            .expect_err("a live credential cannot trade a demo account");
        assert!(
            matches!(error, Error::NoAccount(ref name) if name.contains("live")),
            "{error:?}"
        );
    }

    /// 70.3 batch C: an explicitly configured account the token cannot see is
    /// a configuration error, never a silent trade on another account.
    #[test]
    fn a_configured_account_the_token_cannot_see_is_refused() {
        let fields = json!({
            "client_id": "app-1",
            "client_secret": "secret",
            "access_token": "token",
            "environment": "demo",
            "account_id": "42"
        });
        let credentials =
            Credentials::from_fields(fields.as_object().expect("object")).expect("parses");
        let accounts = vec![TraderAccount {
            ctid_trader_account_id: 7,
            is_live: false,
            trader_login: 1001,
            broker_title_short: "Demo".to_owned(),
        }];
        assert!(
            matches!(
                pick_account(&accounts, &credentials),
                Err(Error::NoAccount(_))
            ),
            "a missing configured account must not fall through to another one"
        );
    }

    #[test]
    fn a_refresh_is_due_at_eighty_percent_of_the_token_life() {
        let fields = json!({
            "client_id": "app-1",
            "client_secret": "secret",
            "access_token": "token",
            "environment": "demo",
            "expires_at": 1_000_000_i64
        });
        let mut credentials =
            Credentials::from_fields(fields.as_object().expect("object")).expect("parses");
        assert!(!credentials.refresh_due(1_000_000 - 600_000));
        assert!(credentials.refresh_due(1_000_000 - 100_000));
        credentials.expires_at = None;
        assert!(!credentials.refresh_due(0));
    }
}

#[cfg(test)]
mod lot_rule_tests {
    use super::*;
    use serde_json::json;

    /// 57.3: the venue's own lot grid and stop distance, taken from `2117`.
    #[test]
    fn the_lot_grid_comes_from_the_full_symbol_entity() {
        let light = json!({
            "symbol": [{ "symbolId": 1, "symbolName": "EUR/USD", "enabled": true }]
        });
        let full = json!({
            "symbol": [{
                "symbolId": 1,
                "digits": 5,
                "lotSize": 10_000_000_i64,
                "minVolume": 100_000_i64,
                "maxVolume": 50_000_000_i64,
                "stepVolume": 100_000_i64,
                "slDistance": 150.0,
                "tpDistance": 200.0,
                "distanceSetIn": 1,
                "swapLong": -8.5,
                "swapShort": 3.2,
                "swapRollover3Days": 3,
                "schedule": [{ "startSecond": 0, "endSecond": 604_800 }],
                "scheduleTimeZone": "Europe/London",
                "holiday": [{ "name": "Christmas", "holidayDate": 18_627, "isRecurring": true }]
            }]
        });
        let list = parse_symbols(&light, &full);
        assert_eq!(list.len(), 1);
        let rules = list[0].lot_rules();
        assert_eq!(rules.lot_step, 0.01);
        assert_eq!(rules.min_lot, 0.01);
        assert_eq!(rules.max_lot, 5.0);
        // `slDistance` is in points unless the venue says percent, and the
        // wider of the two gates both a stop and a take.
        assert_eq!(rules.min_stop, 0.002);
        assert_eq!(list[0].rollover3_days, 3);
        assert_eq!(list[0].swap_long, -8.5);
        assert_eq!(list[0].schedule, vec![(0, 604_800)]);
        assert_eq!(list[0].schedule_time_zone, "Europe/London");
        assert_eq!(list[0].holidays.len(), 1);
        assert_eq!(list[0].holidays[0].name, "Christmas");
        assert!(list[0].holidays[0].recurring);

        // 70.23: the venue's schedule, timezone and holidays reach the
        // instrument the broker learns its converter hours from.
        let hours = instrument_of(&list[0])
            .market_hours
            .expect("venue trading hours");
        assert_eq!(hours.schedule, vec![(0, 604_800)]);
        assert_eq!(hours.timezone, "Europe/London");
        assert_eq!(hours.holidays.len(), 1);
        assert_eq!(hours.holidays[0].day, 18_627);
        assert!(hours.holidays[0].recurring);
    }

    /// A percentage distance needs a price this row does not carry, so it stays
    /// unknown rather than becoming a zero-distance stop.
    #[test]
    fn a_percentage_distance_is_left_unknown() {
        let light = json!({ "symbol": [{ "symbolId": 1, "symbolName": "EUR/USD" }] });
        let full = json!({
            "symbol": [{
                "symbolId": 1,
                "digits": 5,
                "lotSize": 10_000_000_i64,
                "slDistance": 1.5,
                "distanceSetIn": DISTANCE_IN_PERCENTAGE
            }]
        });
        assert_eq!(parse_symbols(&light, &full)[0].lot_rules().min_stop, 0.0);
    }

    /// A venue that says nothing keeps the terminal's own grid.
    #[test]
    fn a_silent_venue_keeps_the_terminal_defaults() {
        let light = json!({ "symbol": [{ "symbolId": 1, "symbolName": "EUR/USD" }] });
        let full = json!({ "symbol": [{ "symbolId": 1, "digits": 5, "lotSize": 10_000_000_i64 }] });
        let rules = parse_symbols(&light, &full)[0].lot_rules();
        assert_eq!(rules.lot_step, oc_core::sizing::DEFAULT_LOT_STEP);
        assert_eq!(rules.min_lot, oc_core::sizing::DEFAULT_MIN_LOT);
        assert_eq!(rules.max_lot, oc_core::sizing::DEFAULT_MAX_LOT);
        assert_eq!(rules.min_stop, 0.0);
    }

    /// The row `/api/symbols` serves carries the same grid, so the client sizes
    /// with the venue's rule and not a copy of its own.
    #[test]
    fn the_symbol_row_carries_the_lot_grid() {
        let info = SymbolInfo {
            symbol_id: 1,
            name: "EUR/USD".to_owned(),
            digits: 5,
            lot_size: 10_000_000,
            min_volume: 100_000,
            max_volume: 50_000_000,
            step_volume: 100_000,
            sl_distance: 150.0,
            distance_is_percent: false,
            ..SymbolInfo::default()
        };
        let symbol = symbol_of(&info);
        assert_eq!(symbol.lot_step, 0.01);
        assert_eq!(symbol.min_lot, 0.01);
        assert_eq!(symbol.max_lot, 5.0);
        assert_eq!(symbol.min_stop, 0.0015);
        assert_eq!(symbol.lot_rules(), info.lot_rules());
    }
}

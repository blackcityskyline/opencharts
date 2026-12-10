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

use std::{fmt, time::Duration};

use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use tokio_tungstenite::{connect_async, tungstenite::Message};

/// The proxy drops an idle socket, so the feed sends a heartbeat this often
/// (docs/CTRADER.md → heartbeat).
pub const HEARTBEAT_EVERY: Duration = Duration::from_secs(10);

/// Payload types this module uses; the numbers are from
/// `openapi-proto-messages`, never derived from a neighbour.
pub mod payload {
    pub const HEARTBEAT: u16 = 51;
    pub const ERROR: u16 = 50;
    pub const APP_AUTH: u16 = 2100;
    pub const APP_AUTH_RES: u16 = 2101;
    pub const ACCOUNT_AUTH: u16 = 2102;
    pub const ACCOUNT_AUTH_RES: u16 = 2103;
    pub const ERROR_PLATFORM: u16 = 2142;
    pub const ACCOUNT_LIST: u16 = 2149;
    pub const ACCOUNT_LIST_RES: u16 = 2150;
    pub const REFRESH_TOKEN: u16 = 2173;
    pub const REFRESH_TOKEN_RES: u16 = 2174;
}

/// No reply in this long is a dead connection, not a slow market.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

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

    /// The environment is refreshed from `OCD_CTRADER_*` only when no stored
    /// account exists, which is the caller's decision.
    pub fn symbols_from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Vec<String> {
        let raw = lookup("OCD_CTRADER_SYMBOLS").unwrap_or_default();
        let list: Vec<String> = raw
            .split(',')
            .map(|entry| entry.trim().to_ascii_uppercase())
            .filter(|entry| !entry.is_empty())
            .collect();
        if list.is_empty() {
            DEFAULT_SYMBOLS
                .iter()
                .map(|name| (*name).to_owned())
                .collect()
        } else {
            list
        }
    }

    /// The oldest instant a proactive refresh starts: 80 % of the token's life
    /// (docs/CTRADER.md → token refresh).
    pub fn refresh_due(&self, now: i64) -> bool {
        self.expires_at
            .is_some_and(|expires_at| expires_at - now <= 2_628_000 / 5)
    }
}

pub const DEFAULT_SYMBOLS: [&str; 5] = ["EURUSD", "GBPUSD", "USDJPY", "XAUUSD", "US500"];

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
            Self::Reauthorize(why) => {
                write!(f, "ctrader token expired, re-authorize ({why})")
            }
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
    pub async fn open(url: &str) -> Result<Self, Error> {
        let (socket, _) = connect_async(url)
            .await
            .map_err(|error| Error::Socket(error.to_string()))?;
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

    /// `51 ProtoHeartbeatEvent`, empty payload: keeps the proxy from dropping
    /// an otherwise idle socket.
    pub async fn send_heartbeat(&mut self) -> Result<(), Error> {
        self.send(payload::HEARTBEAT, json!({})).await.map(|_| ())
    }

    pub async fn close(mut self) {
        let _ = self.socket.close(None).await;
    }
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
}

impl Session {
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
) -> Result<Session, Error> {
    let mut connection = Connection::open(url).await?;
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
    })
}

fn pick_account(
    accounts: &[TraderAccount],
    credentials: &Credentials,
) -> Result<TraderAccount, Error> {
    if let Some(id) = credentials.account_id {
        if let Some(found) = accounts
            .iter()
            .find(|account| account.ctid_trader_account_id == id)
        {
            return Ok(found.clone());
        }
    }
    if let Some(login) = &credentials.login {
        if let Some(found) = accounts
            .iter()
            .find(|account| account.trader_login.to_string() == login.trim())
        {
            return Ok(found.clone());
        }
        return Err(Error::NoAccount(login.clone()));
    }
    accounts
        .iter()
        .find(|account| account.is_live == (credentials.environment == Env::Live))
        .or_else(|| accounts.first())
        .cloned()
        .ok_or_else(|| Error::NoAccount("any: the token has no accounts".to_owned()))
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
            "login": "4292228"
        });
        let credentials =
            Credentials::from_fields(fields.as_object().expect("object")).expect("parses");
        assert_eq!(credentials.client_secret, "THE-SECRET");
        assert_eq!(credentials.login.as_deref(), Some("4292228"));
        let debug = format!("{credentials:?}");
        assert!(!debug.contains("THE-SECRET"), "{debug}");
        assert!(!debug.contains("THE-TOKEN"), "{debug}");

        let back = credentials.to_fields(Some(11));
        assert_eq!(back["client_secret"], json!("THE-SECRET"));
        assert_eq!(back["last_ok"], json!(11));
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

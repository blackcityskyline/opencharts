//! OANDA v20 REST client (docs/BACKEND.md → Market data).
//!
//! Only the parts the terminal needs: the tradable universe and mid-price
//! candles. The paging rule matters — OANDA answers 400 when `from` and `to`
//! together cover more bars than `count`, so the client anchors on `to` and
//! trims the answer to `[from, to)` itself. Times are epoch seconds; OANDA's
//! nanosecond timestamps are truncated before parsing.

use std::fmt;

pub use oc_core::oanda::*;
use serde::Deserialize;

// ── HTTP ──────────────────────────────────────────────────

#[derive(Debug)]
pub struct OandaError(String);

impl fmt::Display for OandaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for OandaError {}

impl From<reqwest::Error> for OandaError {
    fn from(error: reqwest::Error) -> Self {
        Self(error.to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OandaEnv {
    Practice,
}

impl OandaEnv {
    pub(crate) fn from_env_value(value: Option<&str>) -> Result<Self, OandaError> {
        match value {
            None | Some("") | Some("practice") => Ok(Self::Practice),
            Some("live") => Err(OandaError(
                "OANDA_ENV=live is refused: the server is practice-only".to_owned(),
            )),
            Some(other) => Err(OandaError(format!("unknown OANDA_ENV: {other}"))),
        }
    }

    pub(crate) fn base_url(self) -> &'static str {
        match self {
            Self::Practice => "https://api-fxpractice.oanda.com",
        }
    }

    /// The pricing stream lives on its own host: the REST host answers 404 for
    /// `/v3/accounts/{account}/pricing/stream`.
    pub(crate) fn stream_base_url(self) -> &'static str {
        match self {
            Self::Practice => "https://stream-fxpractice.oanda.com",
        }
    }
}

/// The practice credentials every OANDA client needs, read once per connect.
#[derive(Clone, PartialEq, Eq)]
pub struct Credentials {
    token: String,
    account: String,
    env: OandaEnv,
}

/// Never print the token, not even in a `Config` debug dump.
impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credentials")
            .field("token", &"<redacted>")
            .field("account", &self.account)
            .field("env", &self.env)
            .finish()
    }
}

impl Credentials {
    /// Practice credentials for a caller that already has them (tests, wiring).
    pub fn new(token: impl Into<String>, account: impl Into<String>, env: OandaEnv) -> Self {
        Self {
            token: token.into(),
            account: account.into(),
            env,
        }
    }

    /// Reads `OANDA_TOKEN`, `OANDA_ACCOUNT_ID` and `OANDA_ENV` at call time.
    pub fn from_env() -> Result<Self, OandaError> {
        let lookup = |key: &str| std::env::var(key).ok();
        let token = lookup("OANDA_TOKEN")
            .filter(|value| !value.is_empty())
            .ok_or_else(|| OandaError("OANDA_TOKEN is required".to_owned()))?;
        let account = lookup("OANDA_ACCOUNT_ID")
            .filter(|value| !value.is_empty())
            .ok_or_else(|| OandaError("OANDA_ACCOUNT_ID is required".to_owned()))?;
        let env = OandaEnv::from_env_value(lookup("OANDA_ENV").as_deref())?;
        Ok(Self {
            token,
            account,
            env,
        })
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    pub fn account(&self) -> &str {
        &self.account
    }

    pub fn env(&self) -> OandaEnv {
        self.env
    }
}

#[derive(Debug, Clone)]
pub struct OandaClient {
    http: reqwest::Client,
    base: String,
    token: String,
    account: String,
    env: OandaEnv,
    /// Where this client leaves from (66.2); `Route::direct()` by default.
    route: crate::net::Route,
}

impl OandaClient {
    pub fn new(token: impl Into<String>, account: impl Into<String>, env: OandaEnv) -> Self {
        Self {
            http: crate::net::Route::direct().http(crate::net::ClientKind::Rest),
            base: env.base_url().to_owned(),
            token: token.into(),
            account: account.into(),
            env,
            route: crate::net::Route::direct(),
        }
    }

    /// The route the registry row chose (66.2).
    pub fn with_route(mut self, route: crate::net::Route) -> Self {
        self.http = route.http(crate::net::ClientKind::Rest);
        self.route = route;
        self
    }

    pub(crate) fn route(&self) -> &crate::net::Route {
        &self.route
    }

    /// Tests point this at a local mock instead of the practice host.
    pub fn with_base(mut self, base: impl Into<String>) -> Self {
        self.base = base.into();
        self
    }

    pub(crate) fn token(&self) -> &str {
        &self.token
    }

    pub(crate) fn account(&self) -> &str {
        &self.account
    }

    pub fn env(&self) -> OandaEnv {
        self.env
    }

    /// Reads `OANDA_TOKEN`, `OANDA_ACCOUNT_ID` and `OANDA_ENV` at call time.
    pub fn from_env() -> Result<Self, OandaError> {
        let credentials = Credentials::from_env()?;
        Ok(Self::new(
            credentials.token,
            credentials.account,
            credentials.env,
        ))
    }

    async fn get<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<T, OandaError> {
        let response = self
            .http
            .get(format!("{}{path}", self.base))
            .bearer_auth(&self.token)
            .send()
            .await?;
        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(OandaError(format!("OANDA {status}: {body}")));
        }
        Ok(response.json().await?)
    }

    pub async fn instruments(&self) -> Result<Vec<Instrument>, OandaError> {
        #[derive(Deserialize)]
        struct Reply {
            instruments: Vec<Instrument>,
        }
        let reply: Reply = self
            .get(&format!("/v3/accounts/{}/instruments", self.account))
            .await?;
        Ok(reply.instruments)
    }

    pub async fn candles(&self, request: &CandleRequest) -> Result<Vec<Candle>, OandaError> {
        self.fetch(request, false).await
    }

    /// Only bars OANDA has closed. The last M1 bar of a live request is still
    /// forming, and a half-built bar in the cache would never be corrected.
    pub async fn complete_candles(
        &self,
        request: &CandleRequest,
    ) -> Result<Vec<Candle>, OandaError> {
        self.fetch(request, true).await
    }

    async fn fetch(
        &self,
        request: &CandleRequest,
        complete_only: bool,
    ) -> Result<Vec<Candle>, OandaError> {
        let Some(plan) = candle_plan(request) else {
            return Ok(Vec::new());
        };
        #[derive(Deserialize)]
        struct Reply {
            candles: Vec<RawCandle>,
        }
        let reply: Reply = self
            .get(&format!(
                "/v3/instruments/{}/candles?{}",
                plan.instrument, plan.query
            ))
            .await?;
        let mapped = if complete_only {
            complete_candles_from(&reply.candles)
        } else {
            reply.candles.iter().filter_map(oanda_candle).collect()
        };
        Ok(trim_candles(mapped, plan.from_ms, plan.to_ms))
    }
}

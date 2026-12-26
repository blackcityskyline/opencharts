//! OANDA v20 REST client (docs/BACKEND.md → Market data).
//!
//! Only the parts the terminal needs: the tradable universe and mid-price
//! candles. The paging rule matters — OANDA answers 400 when `from` and `to`
//! together cover more bars than `count`, so the client anchors on `to` and
//! trims the answer to `[from, to)` itself. Times are epoch seconds; OANDA's
//! nanosecond timestamps are truncated before parsing.

use std::fmt;

use oc_core::stepper::Anchor;
use serde::{Deserialize, Serialize};

/// Chart id and OANDA granularity for every timeframe the terminal offers.
pub const TIMEFRAMES: [(&str, &str); 16] = [
    ("5s", "S5"),
    ("10s", "S10"),
    ("15s", "S15"),
    ("30s", "S30"),
    ("1m", "M1"),
    ("5m", "M5"),
    ("15m", "M15"),
    ("30m", "M30"),
    ("1h", "H1"),
    ("2h", "H2"),
    ("3h", "H3"),
    ("4h", "H4"),
    ("8h", "H8"),
    ("1d", "D"),
    ("1w", "W"),
    ("1M", "M"),
];

/// Chart timeframe → OANDA granularity. Both spellings are accepted
/// (`15m` and `M15`), so a hand-written request is not silently empty.
pub fn granularity(timeframe: &str) -> Option<&'static str> {
    TIMEFRAMES
        .iter()
        .find(|(id, name)| *id == timeframe || *name == timeframe)
        .map(|(_, name)| *name)
}

/// The chart ids an unknown-timeframe error lists.
pub fn timeframe_ids() -> Vec<&'static str> {
    TIMEFRAMES.iter().map(|(id, _)| *id).collect()
}

pub fn from_instrument(instrument: &str) -> String {
    instrument.replace('_', "").to_uppercase()
}

/// OANDA sends RFC3339 with nanoseconds; parse the whole seconds only.
pub fn to_epoch_seconds(rfc3339: &str) -> Option<i64> {
    let date = rfc3339.get(..19)?;
    let bytes = date.as_bytes();
    if bytes.get(4).copied() != Some(b'-') || bytes.get(7).copied() != Some(b'-') {
        return None;
    }
    if !matches!(bytes.get(10).copied(), Some(b'T' | b't' | b' ')) {
        return None;
    }
    if bytes.get(13).copied() != Some(b':') || bytes.get(16).copied() != Some(b':') {
        return None;
    }
    let year: i64 = date.get(0..4)?.parse().ok()?;
    let month: u32 = date.get(5..7)?.parse().ok()?;
    let day: u32 = date.get(8..10)?.parse().ok()?;
    let hour: i64 = date.get(11..13)?.parse().ok()?;
    let minute: i64 = date.get(14..16)?.parse().ok()?;
    let second: i64 = date.get(17..19)?.parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    if hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    Some(days_from_civil(year, month, day) * 86_400 + hour * 3_600 + minute * 60 + second)
}

/// Milliseconds since the epoch as RFC3339, the form OANDA's `to` wants.
pub fn to_rfc3339(ms: i64) -> String {
    let seconds = ms.div_euclid(1_000);
    let millis = ms.rem_euclid(1_000);
    let days = seconds.div_euclid(86_400);
    let rest = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = rest / 3_600;
    let minute = (rest % 3_600) / 60;
    let second = rest % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

// Howard Hinnant's civil-date algorithms: no date crate for two conversions.
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_index = (i64::from(month) + 9) % 12;
    let day_of_year = (153 * month_index + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let days = days + 719_468;
    let era = if days >= 0 { days } else { days - 146_096 } / 146_097;
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    (
        if month <= 2 { year + 1 } else { year },
        month as u32,
        day as u32,
    )
}

/// Price increment for `displayPrecision` decimals.
///
/// Parse `1e-N` instead of computing `10f64.powi(-N)`: the pow result can be a
/// few ULPs off the decimal value the UI expects (and JS CI shows the same bug
/// for `10 ** -4`). Matches `Number("1e-N")` in the browser.
pub fn price_tick_size(decimals: u32) -> f64 {
    format!("1e-{decimals}")
        .parse()
        .expect("power-of-ten exponent always parses")
}

// ── Raw OANDA payloads ────────────────────────────────────

/// OANDA sends every decimal as a JSON **string** on the real wire
/// (`"marginRate": "0.02"`); the fixtures and older captures use numbers.
/// Accept both so the parser matches the API, not the fixture.
mod decimal {
    use serde::{Deserialize, Deserializer};

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Value {
        Number(f64),
        Text(String),
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<f64, D::Error>
    where
        D: Deserializer<'de>,
    {
        match Value::deserialize(deserializer)? {
            Value::Number(number) => Ok(number),
            Value::Text(text) => text.parse().map_err(serde::de::Error::custom),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Instrument {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(rename = "displayName")]
    pub display_name: String,
    #[serde(rename = "displayPrecision")]
    pub display_precision: u32,
    /// The currency the instrument is quoted in. OANDA sends it; a symbol like
    /// `USOIL` does not spell it (70.16).
    #[serde(rename = "quoteCurrency", default)]
    pub quote_currency: String,
    #[serde(
        rename = "marginRate",
        default,
        deserialize_with = "decimal::deserialize"
    )]
    pub margin_rate: f64,
    /// The venue's trading hours when it sends them (cTrader, 70.23). OANDA's
    /// instrument rows do not, so the converter is treated as always open.
    #[serde(default)]
    pub market_hours: Option<oc_core::broker::MarketHours>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Mid {
    pub o: String,
    pub h: String,
    pub l: String,
    pub c: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RawCandle {
    pub time: String,
    #[serde(default)]
    pub volume: i64,
    #[serde(default)]
    pub complete: bool,
    pub mid: Mid,
}

// ── Terminal-shaped output ────────────────────────────────

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Candle {
    pub time: i64,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub volume: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Symbol {
    pub id: String,
    pub name: String,
    pub display_name: Option<String>,
    pub category: String,
    pub contract_size: f64,
    pub tick_size: f64,
    pub tick_value: f64,
    pub margin_percent: f64,
    pub max_leverage: f64,
    pub commission: f64,
    pub swap_long: f64,
    pub swap_short: f64,
    pub trading_hours_start: Option<String>,
    pub trading_hours_end: Option<String>,
    pub is_active: bool,
    /// Which venue serves it (`oanda`, `binance`, `bybit`) and which market
    /// (`fx`, `spot`, `perp`). Clients that predate crypto ignore them.
    pub source: String,
    pub market: String,
    /// The 56.4a bucket anchor from the symbol's own spec.
    pub rollover_anchor: Anchor,
    /// The venue's own lot grid and stop distance (57.3). Zero means the venue
    /// did not send one and the terminal's default stands in.
    #[serde(default)]
    pub lot_step: f64,
    #[serde(default)]
    pub min_lot: f64,
    #[serde(default)]
    pub max_lot: f64,
    #[serde(default)]
    pub min_stop: f64,
}

impl Symbol {
    /// The venue's grid, or the terminal's default where it said nothing.
    pub fn lot_rules(&self) -> oc_core::sizing::LotRules {
        oc_core::sizing::LotRules {
            lot_step: self.lot_step,
            min_lot: self.min_lot,
            max_lot: self.max_lot,
            min_stop: self.min_stop,
        }
        .resolved()
    }
}

const CATEGORY_ORDER: [&str; 5] = ["FOREX", "INDICES", "METALS", "COMMODITIES", "BONDS"];

pub fn instrument_category(name: &str, kind: &str) -> &'static str {
    if kind == "CURRENCY" {
        return "FOREX";
    }
    if kind == "METAL" {
        return "METALS";
    }
    let name = name.to_uppercase();
    let starts = |prefixes: &[&str]| prefixes.iter().any(|prefix| name.starts_with(prefix));
    if starts(&["XPD", "XPT"]) {
        "METALS"
    } else if starts(&["USB", "DE10YB", "UK10YB"]) {
        "BONDS"
    } else if starts(&[
        "BCO", "WTICO", "NATGAS", "WHEAT", "CORN", "SOYBN", "SUGAR", "XCU",
    ]) {
        "COMMODITIES"
    } else {
        "INDICES"
    }
}

/// Closed bars only; the last bar of a live request is still forming, and a
/// stored half-built M1 bar would never be corrected.
pub fn complete_candles_from(candles: &[RawCandle]) -> Vec<Candle> {
    candles
        .iter()
        .filter(|candle| candle.complete)
        .filter_map(oanda_candle)
        .collect()
}

pub fn oanda_candle(candle: &RawCandle) -> Option<Candle> {
    let parse = |value: &str| value.parse::<f64>().ok();
    Some(Candle {
        time: to_epoch_seconds(&candle.time)?,
        open: parse(&candle.mid.o)?,
        high: parse(&candle.mid.h)?,
        low: parse(&candle.mid.l)?,
        close: parse(&candle.mid.c)?,
        volume: candle.volume,
    })
}

pub fn symbol(instrument: &Instrument) -> Symbol {
    let name = from_instrument(&instrument.name);
    let tick = price_tick_size(instrument.display_precision);
    let margin_rate = if instrument.margin_rate > 0.0 {
        instrument.margin_rate
    } else {
        0.05
    };
    let category = instrument_category(&instrument.name, &instrument.kind).to_owned();
    let rollover_anchor = Anchor::for_symbol(&category, Some("oanda"));
    Symbol {
        id: name.clone(),
        name,
        display_name: Some(instrument.display_name.clone()),
        category,
        contract_size: 1.0,
        tick_size: tick,
        tick_value: tick,
        margin_percent: margin_rate * 100.0,
        max_leverage: (1.0 / margin_rate).round(),
        commission: 0.0,
        swap_long: 0.0,
        swap_short: 0.0,
        trading_hours_start: None,
        trading_hours_end: None,
        is_active: true,
        source: "oanda".to_owned(),
        market: "fx".to_owned(),
        rollover_anchor,
        // 57.3 fills these from the venue's own instrument list.
        lot_step: 0.0,
        min_lot: 0.0,
        max_lot: 0.0,
        min_stop: 0.0,
    }
}

/// FX first, then the other groups, each alphabetically — the order the
/// symbol search and watchlist expect.
pub fn symbols(instruments: &[Instrument]) -> Vec<Symbol> {
    let mut symbols: Vec<Symbol> = instruments.iter().map(symbol).collect();
    symbols.sort_by(|a, b| {
        let rank = |category: &str| {
            CATEGORY_ORDER
                .iter()
                .position(|entry| *entry == category)
                .unwrap_or(CATEGORY_ORDER.len())
        };
        rank(&a.category)
            .cmp(&rank(&b.category))
            .then_with(|| a.name.cmp(&b.name))
    });
    symbols
}

// ── Candles ───────────────────────────────────────────────

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CandleRequest {
    /// Already resolved through the instrument list (`WTICO_USD`, not `WTICOUSD`).
    pub instrument: String,
    pub timeframe: String,
    pub limit: Option<usize>,
    pub from_ms: Option<i64>,
    pub to_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CandlePlan {
    pub instrument: String,
    pub query: String,
    pub from_ms: Option<i64>,
    pub to_ms: Option<i64>,
}

/// Build the request. `to` and `count` only, never `from` with `to`.
pub fn candle_plan(request: &CandleRequest) -> Option<CandlePlan> {
    let granularity = granularity(&request.timeframe)?;
    let count = request.limit.unwrap_or(500).clamp(1, 5_000);
    let mut query = format!("granularity={granularity}&price=M");
    if let Some(to_ms) = request.to_ms {
        query.push_str("&to=");
        query.push_str(&to_rfc3339(to_ms));
    } else if let Some(from_ms) = request.from_ms {
        query.push_str("&from=");
        query.push_str(&to_rfc3339(from_ms));
    }
    query.push_str(&format!("&count={count}"));
    Some(CandlePlan {
        instrument: request.instrument.clone(),
        query,
        from_ms: request.from_ms,
        to_ms: request.to_ms,
    })
}

/// Oldest first, `to` exclusive, only bars inside `[from, to)`.
pub fn trim_candles(
    candles: impl IntoIterator<Item = Candle>,
    from_ms: Option<i64>,
    to_ms: Option<i64>,
) -> Vec<Candle> {
    candles
        .into_iter()
        .filter(|candle| candle.close.is_finite())
        .filter(|candle| from_ms.is_none_or(|from| candle.time * 1_000 >= from))
        .filter(|candle| to_ms.is_none_or(|to| candle.time * 1_000 < to))
        .collect()
}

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

#[cfg(test)]
mod tests {
    use super::Instrument;

    fn parse(margin_rate: &str) -> Instrument {
        serde_json::from_str(&format!(
            r#"{{"name":"EUR_USD","type":"CURRENCY","displayName":"EUR/USD",
                 "displayPrecision":5{margin_rate}}}"#
        ))
        .expect("instrument parses")
    }

    #[test]
    fn a_forming_candle_is_not_a_stored_bar() {
        let raw = |complete: bool| {
            serde_json::from_str::<super::RawCandle>(&format!(
                r#"{{"time":"2024-01-01T00:00:00.000000000Z","volume":1,
                     "complete":{complete},
                     "mid":{{"o":"1","h":"1","l":"1","c":"1"}}}}"#
            ))
            .expect("candle parses")
        };
        assert_eq!(
            super::complete_candles_from(&[raw(true), raw(false)]).len(),
            1
        );
    }

    #[test]
    fn a_symbol_row_carries_its_calendar_anchor() {
        let row = serde_json::to_value(super::symbol(&parse(""))).expect("symbol json");
        assert_eq!(row["rolloverAnchor"], "calendar_day");
    }

    #[test]
    fn an_instrument_margin_rate_accepts_the_wire_string_and_a_number() {
        assert_eq!(parse(r#", "marginRate":"0.02""#).margin_rate, 0.02);
        assert_eq!(parse(r#", "marginRate":0.02"#).margin_rate, 0.02);
        assert_eq!(parse("").margin_rate, 0.0);
    }
}

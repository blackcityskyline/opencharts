//! Cost profiles (docs/ROADMAP.md → 56.2).
//!
//! The feed brokers the terminal reads are data sources; the owner trades on a
//! prop account, so their spreads are not the trading cost. A cost profile is
//! a named set of numbers per symbol (or class of symbols) and per condition:
//! the typical spread, commission per lot, swap and slippage.
//!
//! A report never says "the spread was 1.2 pips" without saying where that
//! number came from. Three sources, in this order: a spread the venue itself
//! recorded (`spread_m1`), the account's profile, then the built-in default
//! per asset class (labelled as a default). A condition with no row falls back
//! to the symbol's `normal` row and says so. Statistics per condition are a
//! median and a 90th percentile, never one average over mixed conditions.
//!
//! `spread_m1` is filled by one sampler: every five seconds it reads the
//! newest quote of each symbol the box streams and keeps a minute's min, avg
//! and max. A cTrader source is the owner's own account feed and records as
//! itself; every other venue is a pure feed broker and is marked `proxy`.

use std::{collections::HashMap, time::Duration};

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    Extension, Json,
};
use oc_core::sessions::Sessions;
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

use crate::{
    audit,
    auth::{ApiError, AuthInfo},
    calendar::CalendarEvent,
    now_seconds, AppState,
};

/// The kv key the condition windows are read from; edited through `/api/kv`.
pub const SETTINGS_KEY: &str = "oc_costs";
/// The built-in profile's id on the wire. An account stores `""` instead.
pub const DEFAULT_PROFILE: &str = "default";
/// `GET /api/costs/coverage` refuses a wider span, like the calendar.
pub const MAX_SPAN_SECS: i64 = 31 * 24 * 60 * 60;
/// A recorded minute older than this is not what an order is about to pay.
const RECORDED_TTL: i64 = 300;
/// The sampler's pause. Five seconds is finer than a minute's high/low by
/// much and costs nothing; the columns are samples, not a time-weighted mean.
const SAMPLE_EVERY: Duration = Duration::from_secs(5);

pub const CONDITIONS: [&str; 5] = ["normal", "red_news", "news", "rollover", "session_open"];
pub const CLASSES: [&str; 6] = ["fx_major", "fx_cross", "metal", "index", "crypto", "other"];

const MAJORS: [&str; 7] = [
    "EURUSD", "GBPUSD", "USDJPY", "USDCHF", "USDCAD", "AUDUSD", "NZDUSD",
];

fn bad(message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "bad_request", message)
}

/// The class a symbol is costed as. Deliberately a string rule, not a venue
/// lookup: a profile must resolve for a symbol whose instrument list has not
/// arrived yet.
pub fn class_of(symbol: &str) -> &'static str {
    let id = base_id(symbol);
    let body: String = id.chars().filter(|c| *c != '_' && *c != '-').collect();
    if MAJORS.contains(&body.as_str()) {
        return "fx_major";
    }
    if body.starts_with("XAU")
        || body.starts_with("XAG")
        || body.starts_with("XPT")
        || body.starts_with("XPD")
    {
        return "metal";
    }
    // A US index or a bond: letters then digits (`NAS100`, `US30`), and the
    // OANDA form carries the quote currency after an underscore.
    if body.len() > 3
        && body.chars().any(|c| c.is_ascii_digit())
        && !body.contains("USDT")
        && !body.contains("USDC")
    {
        return "index";
    }
    if body.contains("USDT")
        || body.contains("USDC")
        || body.starts_with("BTC")
        || body.starts_with("ETH")
    {
        return "crypto";
    }
    if body.len() == 6 && body.chars().all(|c| c.is_ascii_alphabetic()) {
        return "fx_cross";
    }
    "other"
}

/// One cost line: a symbol or `class:<name>` at one condition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Rule {
    pub target: String,
    pub condition: String,
    pub spread_pips: f64,
    pub commission_per_lot: f64,
    pub swap: bool,
    pub slippage_pips: f64,
}

impl Rule {
    fn check(&self) -> Result<(), String> {
        let target = self.target.trim();
        if target.is_empty() {
            return Err("a rule needs a target (a symbol or `class:<name>`)".to_owned());
        }
        if let Some(class) = target.strip_prefix("class:") {
            if !CLASSES.contains(&class) {
                return Err(format!(
                    "`{target}` is not a class; known classes: {}",
                    CLASSES.join(", ")
                ));
            }
        } else if !target
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == ':' || c == '.')
        {
            return Err(format!("{target:?} is not a symbol or `class:<name>`"));
        }
        if !CONDITIONS.contains(&self.condition.as_str()) {
            return Err(format!(
                "`condition` must be one of {}, not {:?}",
                CONDITIONS.join(", "),
                self.condition
            ));
        }
        for (name, value) in [
            ("spreadPips", self.spread_pips),
            ("commissionPerLot", self.commission_per_lot),
            ("slippagePips", self.slippage_pips),
        ] {
            if !value.is_finite() || value < 0.0 {
                return Err(format!("`{name}` must be zero or positive"));
            }
        }
        Ok(())
    }
}

/// The built-in default: a spread per class, with a wider one in the
/// conditions that ask for it. Clearly labelled "default" everywhere it is
/// read, never stored, so it cannot be deleted or silently edited.
pub fn default_rules() -> Vec<Rule> {
    // (class, normal spread in pips, commission per lot, slippage fraction).
    // A pip is 0.0001 for a five-digit FX pair and 0.01 for a coarse symbol:
    // metal 20 pips is $0.20 on gold, index 200 pips is 2.00 points, crypto
    // 200 pips is $2.00 on a BTC quote ticked in cents. Round numbers, not
    // measurements; the page says so.
    let base = [
        ("fx_major", 1.0, 3.5, 0.10),
        ("fx_cross", 1.8, 3.5, 0.10),
        ("metal", 20.0, 3.5, 0.15),
        ("index", 200.0, 0.0, 0.05),
        ("crypto", 200.0, 0.0, 0.05),
        ("other", 2.0, 0.0, 0.10),
    ];
    // A high-impact release, an ordinary news item, the nightly rollover and
    // a session's first quarter hour each widen the normal spread.
    let widened = [
        ("normal", 1.0),
        ("red_news", 4.0),
        ("news", 2.0),
        ("rollover", 2.0),
        ("session_open", 1.4),
    ];
    let mut rules = Vec::new();
    for (class, spread, commission, slip) in base {
        for (condition, factor) in widened {
            rules.push(Rule {
                target: format!("class:{class}"),
                condition: condition.to_owned(),
                spread_pips: spread * factor,
                commission_per_lot: commission,
                swap: true,
                slippage_pips: spread * slip,
            });
        }
    }
    rules
}

pub fn default_profile() -> Profile {
    Profile {
        id: DEFAULT_PROFILE.to_owned(),
        name: "Default (built-in)".to_owned(),
        notes: "Sensible per-class numbers, clearly not measured. A profile of \
                your own replaces them; nothing here is written to the database."
            .to_owned(),
        created_at: 0,
        rules: default_rules(),
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub notes: String,
    pub created_at: i64,
    pub rules: Vec<Rule>,
}

const PROFILE_COLUMNS: &str = "id, name, notes, created_at";

pub(crate) async fn rows(pool: &SqlitePool, owner: &str) -> Result<Vec<Profile>, sqlx::Error> {
    let list: Vec<(String, String, String, i64)> = sqlx::query_as(&format!(
        "SELECT {PROFILE_COLUMNS} FROM cost_profiles WHERE owner = ? ORDER BY created_at, name"
    ))
    .bind(owner)
    .fetch_all(pool)
    .await?;
    let mut profiles = Vec::with_capacity(list.len());
    for (id, name, notes, created_at) in list {
        profiles.push(Profile {
            rules: rules_of(pool, &id).await?,
            id,
            name,
            notes,
            created_at,
        });
    }
    Ok(profiles)
}

pub(crate) async fn one(
    pool: &SqlitePool,
    owner: &str,
    id: &str,
) -> Result<Option<Profile>, sqlx::Error> {
    let row: Option<(String, String, String, i64)> = sqlx::query_as(&format!(
        "SELECT {PROFILE_COLUMNS} FROM cost_profiles WHERE owner = ? AND id = ?"
    ))
    .bind(owner)
    .bind(id)
    .fetch_optional(pool)
    .await?;
    match row {
        Some((id, name, notes, created_at)) => Ok(Some(Profile {
            rules: rules_of(pool, &id).await?,
            id,
            name,
            notes,
            created_at,
        })),
        None => Ok(None),
    }
}

async fn rules_of(pool: &SqlitePool, profile: &str) -> Result<Vec<Rule>, sqlx::Error> {
    let list: Vec<(String, String, f64, f64, i64, f64)> = sqlx::query_as(
        "SELECT target, condition, spread_pips, commission_per_lot, swap, slippage_pips \
         FROM cost_rules WHERE profile_id = ? ORDER BY target, condition",
    )
    .bind(profile)
    .fetch_all(pool)
    .await?;
    Ok(list
        .into_iter()
        .map(
            |(target, condition, spread_pips, commission_per_lot, swap, slippage_pips)| Rule {
                target,
                condition,
                spread_pips,
                commission_per_lot,
                swap: swap != 0,
                slippage_pips,
            },
        )
        .collect())
}

/// A profile chosen by an account must exist. `""` (the account's own cost
/// model) and the built-in id are fine.
pub(crate) async fn check_profile(state: &AppState, value: &str) -> Result<String, ApiError> {
    let value = value.trim();
    if value.is_empty() || value == DEFAULT_PROFILE {
        return Ok(value.to_owned());
    }
    let found = one(&state.pool, &crate::sources::owner(), value)
        .await
        .map_err(ApiError::internal)?;
    match found {
        Some(_) => Ok(value.to_owned()),
        None => Err(bad(format!("`costProfile` names no profile: {value:?}"))),
    }
}

/// The windows a condition is classified with, from kv `oc_costs`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConditionSettings {
    #[serde(default = "default_red_before")]
    pub red_news_before: i64,
    #[serde(default = "default_red_after")]
    pub red_news_after: i64,
    #[serde(default = "default_news_before")]
    pub news_before: i64,
    #[serde(default = "default_news_after")]
    pub news_after: i64,
    #[serde(default = "default_rollover_from")]
    pub rollover_from: String,
    #[serde(default = "default_rollover_to")]
    pub rollover_to: String,
    #[serde(default = "default_session_open")]
    pub session_open_minutes: i64,
}

fn default_red_before() -> i64 {
    300
}
fn default_red_after() -> i64 {
    900
}
fn default_news_before() -> i64 {
    300
}
fn default_news_after() -> i64 {
    900
}
fn default_rollover_from() -> String {
    "20:55".to_owned()
}
fn default_rollover_to() -> String {
    "21:05".to_owned()
}
fn default_session_open() -> i64 {
    15
}

impl Default for ConditionSettings {
    fn default() -> Self {
        Self {
            red_news_before: default_red_before(),
            red_news_after: default_red_after(),
            news_before: default_news_before(),
            news_after: default_news_after(),
            rollover_from: default_rollover_from(),
            rollover_to: default_rollover_to(),
            session_open_minutes: default_session_open(),
        }
    }
}

impl ConditionSettings {
    fn check(&self) -> Result<(), String> {
        for (name, value) in [
            ("redNewsBefore", self.red_news_before),
            ("redNewsAfter", self.red_news_after),
            ("newsBefore", self.news_before),
            ("newsAfter", self.news_after),
            ("sessionOpenMinutes", self.session_open_minutes),
        ] {
            if !(0..=24 * 3600).contains(&value) {
                return Err(format!("`{name}` must be 0..86400"));
            }
        }
        for (name, value) in [
            ("rolloverFrom", &self.rollover_from),
            ("rolloverTo", &self.rollover_to),
        ] {
            if minute_of_day(value).is_none() {
                return Err(format!("`{name}` must be HH:MM"));
            }
        }
        Ok(())
    }
}

fn minute_of_day(value: &str) -> Option<u16> {
    let (hours, minutes) = value.trim().split_once(':')?;
    let hours: u16 = hours.parse().ok()?;
    let minutes: u16 = minutes.parse().ok()?;
    (hours < 24 && minutes < 60).then_some(hours * 60 + minutes)
}

/// The stored settings, or the defaults when the key is absent or unreadable.
/// A broken window must not stop a backtest: it logs and uses the defaults.
pub async fn conditions(state: &AppState) -> ConditionSettings {
    let raw = match crate::kv::get_value(&state.pool, SETTINGS_KEY).await {
        Ok(Some(raw)) => raw,
        Ok(None) => return ConditionSettings::default(),
        Err(error) => {
            tracing::warn!(%error, "the cost condition settings are unreadable");
            return ConditionSettings::default();
        }
    };
    match serde_json::from_str::<ConditionSettings>(&raw) {
        Ok(settings) if settings.check().is_ok() => settings,
        Ok(settings) => {
            tracing::warn!(reason = ?settings.check(), "bad cost condition settings; using defaults");
            ConditionSettings::default()
        }
        Err(error) => {
            tracing::warn!(%error, "bad cost condition settings; using defaults");
            ConditionSettings::default()
        }
    }
}

fn in_window(ts: i64, event: i64, before: i64, after: i64) -> bool {
    ts >= event - before && ts < event + after
}

fn session_open(sessions: &Sessions, ts: i64, minutes: i64) -> bool {
    if minutes <= 0 {
        return false;
    }
    sessions.list().iter().any(|session| {
        session
            .minute_of(ts)
            .is_some_and(|minute| i64::from(minute) < minutes)
    })
}

/// The condition the clock and the calendar give one symbol at `ts`. Precedence
/// is deliberate: a high-impact release outranks an ordinary item, which
/// outranks the nightly rollover and a session's first minutes.
pub fn condition_at(
    settings: &ConditionSettings,
    events: &[CalendarEvent],
    sessions: &Sessions,
    symbol: &str,
    ts: i64,
) -> &'static str {
    let relevant = |event: &&CalendarEvent, before: i64, after: i64| {
        !event.currency.is_empty()
            && event.impact != "holiday"
            && currency_matches(symbol, &event.currency)
            && in_window(ts, event.ts, before, after)
    };
    // A high-impact release outranks an ordinary item even when both windows
    // hold: the wider spread is the honest one. Each impact has its own window.
    if events.iter().any(|event| {
        event.impact == "high"
            && relevant(&event, settings.red_news_before, settings.red_news_after)
    }) {
        return "red_news";
    }
    if events
        .iter()
        .any(|event| relevant(&event, settings.news_before, settings.news_after))
    {
        return "news";
    }
    let minute = ts.rem_euclid(86_400) / 60;
    if let (Some(from), Some(to)) = (
        minute_of_day(&settings.rollover_from),
        minute_of_day(&settings.rollover_to),
    ) {
        let inside = if from <= to {
            minute >= i64::from(from) && minute < i64::from(to)
        } else {
            minute >= i64::from(from) || minute < i64::from(to)
        };
        if inside {
            return "rollover";
        }
    }
    if session_open(sessions, ts, settings.session_open_minutes) {
        return "session_open";
    }
    "normal"
}

/// Whether a calendar event's currency is one the symbol is exposed to. A
/// six-letter pair names both; a digit id (`NAS100`, `GER40`) names neither,
/// so the common indices are mapped. ponytail: a fixed table; a full mapping
/// would come from the venue's instrument spec when one is loaded.
fn currency_matches(symbol: &str, currency: &str) -> bool {
    let id = base_id(symbol);
    let currency = currency.trim().to_ascii_uppercase();
    if currency.is_empty() {
        return false;
    }
    id.contains(&currency)
        || matches!(
            (id.as_str(), currency.as_str()),
            ("US30", "USD")
                | ("NAS100", "USD")
                | ("SPX500", "USD")
                | ("US500", "USD")
                | ("GER40", "EUR")
                | ("DE30", "EUR")
                | ("UK100", "GBP")
                | ("JP225", "JPY")
        )
}

/// The symbol without its venue or perpetual suffix, uppercased: the form a
/// profile rule is written in.
fn base_id(symbol: &str) -> String {
    symbol
        .trim()
        .rsplit_once(':')
        .map_or(symbol.trim(), |(_, id)| id)
        .trim_end_matches(".P")
        .to_ascii_uppercase()
}

/// The events and sessions one classify pass needs: read once per list or
/// report, not once per minute.
pub struct Clock {
    pub settings: ConditionSettings,
    pub sessions: Sessions,
    events: Vec<CalendarEvent>,
    from: i64,
    to: i64,
}

impl Clock {
    pub async fn read(state: &AppState, from: i64, to: i64) -> Result<Self, ApiError> {
        let settings = conditions(state).await;
        let pad = settings
            .red_news_before
            .max(settings.red_news_after)
            .max(settings.news_before)
            .max(settings.news_after);
        let events = crate::calendar::query(
            &state.pool,
            from.saturating_sub(pad),
            to.saturating_add(pad),
            &[],
            &[],
        )
        .await
        .map_err(ApiError::internal)?;
        Ok(Self {
            settings,
            // The UI edits `oc_sessions` (38.4); session_open must follow it.
            sessions: crate::sessions::load(&state.pool, &state.sessions_config()).await,
            events,
            from,
            to,
        })
    }

    pub fn condition(&self, symbol: &str, ts: i64) -> &'static str {
        condition_at(&self.settings, &self.events, &self.sessions, symbol, ts)
    }

    pub fn span(&self) -> (i64, i64) {
        (self.from, self.to)
    }
}

/// One recorded minute.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Recorded {
    pub ts: i64,
    pub spread_pips: f64,
    pub proxy: bool,
}

pub async fn recorded(
    pool: &SqlitePool,
    symbol: &str,
    ts: i64,
) -> Result<Option<Recorded>, sqlx::Error> {
    let row: Option<(i64, f64, i64)> = sqlx::query_as(
        "SELECT ts, avg, proxy FROM spread_m1 WHERE symbol = ? AND ts <= ? AND ts >= ? \
         ORDER BY ts DESC LIMIT 1",
    )
    .bind(symbol)
    .bind(ts)
    .bind(ts - RECORDED_TTL)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(ts, spread_pips, proxy)| Recorded {
        ts,
        spread_pips,
        proxy: proxy != 0,
    }))
}

fn pick<'a>(rules: &'a [Rule], symbol: &str, condition: &str) -> Option<&'a Rule> {
    let id = symbol.trim().to_ascii_uppercase();
    let class = format!("class:{}", class_of(symbol));
    rules
        .iter()
        .find(|rule| rule.condition == condition && rule.target.trim().eq_ignore_ascii_case(&id))
        .or_else(|| {
            rules.iter().find(|rule| {
                rule.condition == condition && rule.target.trim().eq_ignore_ascii_case(&class)
            })
        })
}

fn zero_rule(target: &str, condition: &str) -> Rule {
    Rule {
        target: target.to_owned(),
        condition: condition.to_owned(),
        spread_pips: 0.0,
        commission_per_lot: 0.0,
        swap: true,
        slippage_pips: 0.0,
    }
}

/// What one decision costs, and where each number came from.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Resolved {
    /// What the clock said, e.g. `red_news`.
    pub condition: String,
    pub spread_pips: f64,
    /// `recorded`, `profile` or `default`: the spread's own label.
    pub spread_source: String,
    /// A recorded row that came from a pure feed broker, never silent.
    pub proxy: bool,
    pub recorded_at: Option<i64>,
    /// The condition whose rule was used (`normal` when the asked-for one is
    /// empty everywhere), and the class the symbol was costed as.
    pub fell_back_to: Option<String>,
    pub class: String,
    pub commission_per_lot: f64,
    pub swap: bool,
    pub slippage_pips: f64,
}

/// The three steps, in order: recorded, the account's profile, the built-in
/// default. A symbol beats a class; a condition that has no row anywhere
/// falls back to `normal` and says so.
pub async fn resolve(
    state: &AppState,
    profile: &str,
    symbol: &str,
    ts: i64,
) -> Result<Resolved, ApiError> {
    if symbol.trim().is_empty() {
        return Err(bad("`symbol` is required"));
    }
    let clock = Clock::read(state, ts, ts.saturating_add(1)).await?;
    let condition = clock.condition(symbol, ts).to_owned();

    let own = if profile.trim().is_empty() || profile.trim() == DEFAULT_PROFILE {
        None
    } else {
        match one(&state.pool, &crate::sources::owner(), profile.trim())
            .await
            .map_err(ApiError::internal)?
        {
            Some(own) => Some(own),
            None => return Err(bad(format!("`profile` names no profile: {profile:?}"))),
        }
    };
    let default = default_rules();
    let mut fell_back_to = None;
    let mut spread_source = "default";
    let mut rule = None;
    if let Some(own) = &own {
        rule = pick(&own.rules, symbol, &condition);
        if rule.is_some() {
            spread_source = "profile";
        }
    }
    if rule.is_none() {
        if let Some(own) = &own {
            rule = pick(&own.rules, symbol, "normal");
            if rule.is_some() {
                spread_source = "profile";
            }
        }
        if rule.is_none() {
            rule = pick(&default, symbol, &condition);
        }
    }
    if rule.is_none() {
        rule = pick(&default, symbol, "normal");
    }
    // A `normal` row is not a fallback, however it was found; anything else
    // that had to borrow `normal` says so.
    if condition != "normal" && rule.is_none_or(|found| found.condition != condition) {
        fell_back_to = Some("normal".to_owned());
    }
    let rule = rule
        .cloned()
        .unwrap_or_else(|| zero_rule(symbol, &condition));
    let mut spread_pips = rule.spread_pips;
    let mut proxy = false;
    let mut recorded_at = None;
    if let Some(hit) = recorded(&state.pool, symbol, ts)
        .await
        .map_err(ApiError::internal)?
    {
        spread_pips = hit.spread_pips;
        spread_source = "recorded";
        proxy = hit.proxy;
        recorded_at = Some(hit.ts);
    }
    Ok(Resolved {
        condition,
        spread_pips,
        spread_source: spread_source.to_owned(),
        proxy,
        recorded_at,
        fell_back_to,
        class: class_of(symbol).to_owned(),
        commission_per_lot: rule.commission_per_lot,
        swap: rule.swap,
        slippage_pips: rule.slippage_pips,
    })
}

/// Median and 90th percentile of one condition's recorded spreads.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ConditionStats {
    pub condition: String,
    pub samples: usize,
    /// Of `samples`, how many came from a pure feed broker (the rest are the
    /// owner's own recorded spreads).
    pub proxy_samples: usize,
    pub median_pips: f64,
    pub p90_pips: f64,
    pub min_pips: f64,
    pub max_pips: f64,
}

/// A range a report may ask for: positive, at most 31 days, no overflow.
fn checked_span(from: i64, to: i64) -> Result<(), ApiError> {
    let span = to
        .checked_sub(from)
        .ok_or_else(|| bad("the range is not a span"))?;
    if span <= 0 {
        return Err(bad("`from` must be before `to`"));
    }
    if span > MAX_SPAN_SECS {
        return Err(bad("the span is wider than 31 days"));
    }
    Ok(())
}

fn median(sorted: &[f64]) -> f64 {
    let mid = sorted.len() / 2;
    if sorted.len().is_multiple_of(2) {
        (sorted[mid - 1] + sorted[mid]) / 2.0
    } else {
        sorted[mid]
    }
}

/// Nearest-rank p90: the smallest sample at or above the 90th percentile.
fn p90(sorted: &[f64]) -> f64 {
    let rank = ((sorted.len() as f64) * 0.9).ceil() as usize;
    sorted[rank.saturating_sub(1).min(sorted.len() - 1)]
}

/// `GET /api/costs/stats`: per condition, over one symbol and range.
pub async fn condition_stats(
    state: &AppState,
    symbol: &str,
    from: i64,
    to: i64,
) -> Result<Vec<ConditionStats>, ApiError> {
    if symbol.trim().is_empty() {
        return Err(bad("`symbol` is required"));
    }
    checked_span(from, to)?;
    let clock = Clock::read(state, from, to).await?;
    let rows: Vec<(i64, f64, i64)> = sqlx::query_as(
        "SELECT ts, avg, proxy FROM spread_m1 WHERE symbol = ? AND ts >= ? AND ts < ? ORDER BY ts",
    )
    .bind(symbol)
    .bind(from)
    .bind(to)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    // A pure feed broker's row is a proxy; it must not share a bucket with the
    // owner's own recorded spreads. When a condition has only proxy rows the
    // bucket says so rather than disappearing.
    let mut buckets: HashMap<&'static str, (Vec<f64>, Vec<f64>)> = HashMap::new();
    for (ts, spread, proxy) in rows {
        let entry = buckets.entry(clock.condition(symbol, ts)).or_default();
        if proxy != 0 {
            entry.1.push(spread);
        } else {
            entry.0.push(spread);
        }
    }
    let mut list: Vec<ConditionStats> = buckets
        .into_iter()
        .map(|(condition, (mut own, mut proxy))| {
            let proxy_only = own.is_empty();
            let proxy_count = proxy.len();
            let (values, proxy_samples) = if proxy_only {
                (&mut proxy, proxy_count)
            } else {
                (&mut own, 0)
            };
            values.sort_by(f64::total_cmp);
            ConditionStats {
                condition: condition.to_owned(),
                samples: values.len(),
                proxy_samples,
                median_pips: median(values),
                p90_pips: p90(values),
                min_pips: values[0],
                max_pips: values[values.len() - 1],
            }
        })
        .collect();
    list.sort_by_key(|bucket| {
        CONDITIONS
            .iter()
            .position(|name| *name == bucket.condition)
            .unwrap_or(CONDITIONS.len())
    });
    Ok(list)
}

/// How much of one symbol's period used recorded numbers, the profile or the
/// built-in default; the three fractions add up to the whole period.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Coverage {
    pub symbol: String,
    pub from: i64,
    pub to: i64,
    pub minutes: i64,
    pub recorded: i64,
    /// Of the recorded minutes, how many came from a pure feed broker.
    pub proxy: i64,
    pub profile: i64,
    /// Minutes counted as `profile` whose condition had no row and used the
    /// symbol's `normal` one (also a subset of `profile`).
    pub profile_fallback: i64,
    pub default: i64,
    pub recorded_fraction: f64,
    pub profile_fraction: f64,
    pub default_fraction: f64,
}

pub async fn coverage(
    state: &AppState,
    profile: &str,
    symbol: &str,
    from: i64,
    to: i64,
) -> Result<Coverage, ApiError> {
    if symbol.trim().is_empty() {
        return Err(bad("`symbol` is required"));
    }
    checked_span(from, to)?;
    let clock = Clock::read(state, from, to).await?;
    let own = if profile.trim().is_empty() || profile.trim() == DEFAULT_PROFILE {
        Vec::new()
    } else {
        match one(&state.pool, &crate::sources::owner(), profile.trim())
            .await
            .map_err(ApiError::internal)?
        {
            Some(profile) => profile.rules,
            None => return Err(bad(format!("`profile` names no profile: {profile:?}"))),
        }
    };
    let rows: Vec<(i64, i64)> =
        sqlx::query_as("SELECT ts, proxy FROM spread_m1 WHERE symbol = ? AND ts >= ? AND ts < ?")
            .bind(symbol)
            .bind(from)
            .bind(to)
            .fetch_all(&state.pool)
            .await
            .map_err(ApiError::internal)?;
    let recorded: HashMap<i64, bool> = rows
        .into_iter()
        .map(|(ts, proxy)| (ts, proxy != 0))
        .collect();
    let mut result = Coverage {
        symbol: symbol.to_owned(),
        from,
        to,
        minutes: 0,
        recorded: 0,
        proxy: 0,
        profile: 0,
        profile_fallback: 0,
        default: 0,
        recorded_fraction: 0.0,
        profile_fraction: 0.0,
        default_fraction: 0.0,
    };
    let start = from.div_euclid(60) * 60;
    let mut ts = start;
    while ts < to {
        if ts >= from {
            result.minutes += 1;
            match recorded.get(&ts) {
                Some(proxy) => {
                    result.recorded += 1;
                    if *proxy {
                        result.proxy += 1;
                    }
                }
                None => {
                    let condition = clock.condition(symbol, ts);
                    let direct = pick(&own, symbol, condition).is_some();
                    let borrowing = !direct && pick(&own, symbol, "normal").is_some();
                    if direct || borrowing {
                        result.profile += 1;
                        if borrowing && condition != "normal" {
                            result.profile_fallback += 1;
                        }
                    } else {
                        result.default += 1;
                    }
                }
            }
        }
        ts += 60;
    }
    if result.minutes > 0 {
        let whole = result.minutes as f64;
        result.recorded_fraction = result.recorded as f64 / whole;
        result.profile_fraction = result.profile as f64 / whole;
        result.default_fraction = result.default as f64 / whole;
    }
    Ok(result)
}

/// Record one minute's samples. `INSERT OR REPLACE`: the last flush wins if a
/// restart repeats a minute.
pub async fn flush(pool: &SqlitePool, minute: i64, buckets: &HashMap<String, Bucket>) {
    for (symbol, bucket) in buckets {
        if bucket.samples == 0 {
            continue;
        }
        let result = sqlx::query(
            "INSERT OR REPLACE INTO spread_m1 (symbol, ts, source, min, avg, max, proxy) \
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(symbol)
        .bind(minute * 60)
        .bind(&bucket.source)
        .bind(bucket.min)
        .bind(bucket.sum / bucket.samples as f64)
        .bind(bucket.max)
        .bind(i64::from(bucket.proxy))
        .execute(pool)
        .await;
        if let Err(error) = result {
            tracing::warn!(%symbol, %error, "spread_m1 write failed");
        }
    }
}

/// One symbol's samples inside the current minute.
#[derive(Default)]
pub struct Bucket {
    pub min: f64,
    pub max: f64,
    pub sum: f64,
    pub samples: i64,
    pub source: String,
    pub proxy: bool,
}

impl Bucket {
    pub fn add(&mut self, spread: f64, source: &str, proxy: bool) {
        if self.samples == 0 {
            self.min = spread;
            self.max = spread;
        } else {
            self.min = self.min.min(spread);
            self.max = self.max.max(spread);
        }
        self.sum += spread;
        self.samples += 1;
        if self.source.is_empty() {
            self.source = source.to_owned();
        }
        self.proxy = proxy;
    }
}

/// A tick's spread in pips, using the contract the account would trade.
pub fn spread_pips(state: &AppState, symbol: &str, bid: f64, ask: f64) -> Option<f64> {
    if !bid.is_finite() || !ask.is_finite() || ask < bid || bid <= 0.0 {
        return None;
    }
    let tick = crate::paper::symbol_spec(state, symbol).map_or(1e-4, |spec| spec.tick_size);
    let pip = if tick >= 1e-3 { 0.01 } else { 1e-4 };
    Some((ask - bid) / pip)
}

pub fn spawn(state: AppState) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(SAMPLE_EVERY);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut buckets: HashMap<String, Bucket> = HashMap::new();
        let mut minute = now_seconds() / 60;
        loop {
            tick.tick().await;
            let current = now_seconds() / 60;
            if current != minute {
                flush(&state.pool, minute, &buckets).await;
                buckets.clear();
                minute = current;
            }
            for symbol in state.ticks().symbols() {
                let Some(quote) = state.ticks().latest(&symbol) else {
                    continue;
                };
                // A dead feed keeps its last tick forever; only a fresh quote
                // may become a recorded minute.
                if now_seconds() - quote.ts > 2 * SAMPLE_EVERY.as_secs() as i64 {
                    continue;
                }
                let Some(spread) = spread_pips(&state, &symbol, quote.bid, quote.ask) else {
                    continue;
                };
                let source = crate::source::VenueSymbol::parse(&symbol)
                    .map(|venue| venue.source)
                    .unwrap_or(crate::source::SourceId::Oanda);
                let proxy = source != crate::source::SourceId::Ctrader;
                buckets
                    .entry(symbol)
                    .or_default()
                    .add(spread, source.venue(), proxy);
            }
        }
    });
}

/// Cost numbers are the owner's decision: a bearer token belongs to an agent
/// whose results those numbers move, so it may read, not write.
pub(crate) fn session_only(auth: Option<&AuthInfo>) -> Result<(), ApiError> {
    if auth.is_some_and(AuthInfo::is_session) {
        return Ok(());
    }
    Err(ApiError::new(
        StatusCode::FORBIDDEN,
        "session_required",
        "only a password session may change a cost profile",
    ))
}

async fn log(
    state: &AppState,
    auth: Option<&AuthInfo>,
    action: &str,
    id: &str,
    detail: serde_json::Value,
    result: &str,
) {
    if let Err(error) = audit::record(
        &state.pool,
        &audit::actor(auth),
        action,
        Some(id),
        detail,
        result,
    )
    .await
    {
        tracing::warn!("audit write failed for {action}: {error}");
    }
}

/// `GET /api/costs/profiles`: the built-in default first, then the owner's.
pub async fn list(State(state): State<AppState>) -> Result<Json<Vec<Profile>>, ApiError> {
    let mut list = vec![default_profile()];
    list.extend(
        rows(&state.pool, &crate::sources::owner())
            .await
            .map_err(ApiError::internal)?,
    );
    Ok(Json(list))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateBody {
    pub name: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub rules: Option<Vec<Rule>>,
}

fn check_rules(rules: &[Rule]) -> Result<(), ApiError> {
    let mut seen = std::collections::HashSet::new();
    for rule in rules {
        rule.check().map_err(bad)?;
        let key = (base_id(&rule.target), rule.condition.clone());
        if !seen.insert(key) {
            return Err(bad(format!(
                "two rules for {} at {:?}",
                rule.target, rule.condition
            )));
        }
    }
    Ok(())
}

fn new_id() -> String {
    crate::api_tokens::random_hex::<16>()
        .unwrap_or_else(|_| format!("cst-{}-{}", now_seconds(), std::process::id()))
}

async fn write_rules(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    profile: &str,
    rules: &[Rule],
) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM cost_rules WHERE profile_id = ?")
        .bind(profile)
        .execute(&mut **tx)
        .await?;
    for rule in rules {
        sqlx::query(
            "INSERT INTO cost_rules (profile_id, target, condition, spread_pips, \
             commission_per_lot, swap, slippage_pips) VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(profile)
        .bind(rule.target.trim())
        .bind(&rule.condition)
        .bind(rule.spread_pips)
        .bind(rule.commission_per_lot)
        .bind(i64::from(rule.swap))
        .bind(rule.slippage_pips)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

fn check_name(value: &str) -> Result<String, ApiError> {
    let text = value.trim();
    if text.is_empty() {
        return Err(bad("`name` is required"));
    }
    if text.len() > 80 {
        return Err(bad("`name` holds at most 80 characters"));
    }
    Ok(text.to_owned())
}

/// `POST /api/costs/profiles`.
pub async fn create(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Json(body): Json<CreateBody>,
) -> Result<Json<Profile>, ApiError> {
    session_only(auth.as_ref().map(|Extension(info)| info))?;
    let name = check_name(&body.name)?;
    let notes = body.notes.trim().to_owned();
    let rules = body.rules.unwrap_or_default();
    check_rules(&rules)?;
    let id = new_id();
    let owner = crate::sources::owner();
    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;
    let inserted = sqlx::query(
        "INSERT INTO cost_profiles (id, owner, name, notes, created_at) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&owner)
    .bind(&name)
    .bind(&notes)
    .bind(now_seconds())
    .execute(&mut *tx)
    .await;
    if let Err(error) = inserted {
        return Err(match error {
            sqlx::Error::Database(ref failure) if failure.is_unique_violation() => {
                bad(format!("there is already a cost profile named {name:?}"))
            }
            other => ApiError::internal(other),
        });
    }
    write_rules(&mut tx, &id, &rules)
        .await
        .map_err(ApiError::internal)?;
    tx.commit().await.map_err(ApiError::internal)?;
    log(
        &state,
        auth.as_ref().map(|Extension(info)| info),
        "cost.profile_create",
        &id,
        serde_json::json!({ "name": name, "rules": rules.len() }),
        "ok",
    )
    .await;
    let created = one(&state.pool, &owner, &id)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::internal("the cost profile vanished"))?;
    Ok(Json(created))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchBody {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    /// Replaces the whole rule list; omitted keeps it.
    #[serde(default)]
    pub rules: Option<Vec<Rule>>,
}

/// `PATCH /api/costs/profiles/{id}`.
pub async fn patch(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Path(id): Path<String>,
    Json(body): Json<PatchBody>,
) -> Result<Json<Profile>, ApiError> {
    session_only(auth.as_ref().map(|Extension(info)| info))?;
    let owner = crate::sources::owner();
    let current = one(&state.pool, &owner, &id)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "not_found", "no such profile"))?;
    let name = match body.name {
        Some(value) => check_name(&value)?,
        None => current.name.clone(),
    };
    let notes = body
        .notes
        .map(|value| value.trim().to_owned())
        .unwrap_or(current.notes);
    // Validate before the first write: a bad rule must not leave a rename
    // behind while the client reads a 400.
    if let Some(rules) = body.rules.as_ref() {
        check_rules(rules)?;
    }
    let rule_count = body.rules.as_ref().map(Vec::len);
    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;
    let updated = sqlx::query("UPDATE cost_profiles SET name = ?, notes = ? WHERE id = ?")
        .bind(&name)
        .bind(&notes)
        .bind(&id)
        .execute(&mut *tx)
        .await;
    if let Err(error) = updated {
        return Err(match error {
            sqlx::Error::Database(ref failure) if failure.is_unique_violation() => {
                bad(format!("there is already a cost profile named {name:?}"))
            }
            other => ApiError::internal(other),
        });
    }
    if let Some(rules) = body.rules.as_ref() {
        write_rules(&mut tx, &id, rules)
            .await
            .map_err(ApiError::internal)?;
    }
    tx.commit().await.map_err(ApiError::internal)?;
    log(
        &state,
        auth.as_ref().map(|Extension(info)| info),
        "cost.profile_update",
        &id,
        serde_json::json!({ "name": name, "rules": rule_count }),
        "ok",
    )
    .await;
    let updated = one(&state.pool, &owner, &id)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::internal("the cost profile vanished"))?;
    Ok(Json(updated))
}

/// `DELETE /api/costs/profiles/{id}`. Refused while an account trades on it:
/// a deleted profile would turn that account's costs into defaults silently.
pub async fn remove(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    session_only(auth.as_ref().map(|Extension(info)| info))?;
    let owner = crate::sources::owner();
    let used: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM accounts WHERE cost_profile = ?")
        .bind(&id)
        .fetch_one(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    if used > 0 {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "conflict",
            format!("{used} account(s) still trade on this profile"),
        ));
    }
    let deleted = sqlx::query("DELETE FROM cost_profiles WHERE owner = ? AND id = ?")
        .bind(&owner)
        .bind(&id)
        .execute(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    if deleted.rows_affected() == 0 {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            "no such profile",
        ));
    }
    log(
        &state,
        auth.as_ref().map(|Extension(info)| info),
        "cost.profile_delete",
        &id,
        serde_json::json!({}),
        "ok",
    )
    .await;
    Ok(Json(serde_json::json!({ "deleted": id })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpreadQuery {
    pub symbol: String,
    #[serde(default)]
    pub profile: Option<String>,
    #[serde(default)]
    pub at: Option<i64>,
}

/// `GET /api/costs/spread`: what one decision costs now, and where from.
pub async fn spread(
    State(state): State<AppState>,
    Query(query): Query<SpreadQuery>,
) -> Result<Json<Resolved>, ApiError> {
    let at = query.at.unwrap_or_else(now_seconds);
    let profile = query.profile.unwrap_or_default();
    Ok(Json(resolve(&state, &profile, &query.symbol, at).await?))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RangeQuery {
    pub symbol: String,
    pub from: i64,
    pub to: i64,
    #[serde(default)]
    pub profile: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatsQuery {
    pub symbol: String,
    pub from: i64,
    pub to: i64,
}

/// `GET /api/costs/stats`: median and p90 per condition. Recorded spreads do
/// not depend on a profile, so there is no `profile` parameter to ignore.
pub async fn stats(
    State(state): State<AppState>,
    Query(query): Query<StatsQuery>,
) -> Result<Json<Vec<ConditionStats>>, ApiError> {
    Ok(Json(
        condition_stats(&state, &query.symbol, query.from, query.to).await?,
    ))
}

/// `GET /api/costs/coverage`: recorded / profile / default fractions.
pub async fn coverage_handler(
    State(state): State<AppState>,
    Query(query): Query<RangeQuery>,
) -> Result<Json<Coverage>, ApiError> {
    let profile = query.profile.unwrap_or_default();
    Ok(Json(
        coverage(&state, &profile, &query.symbol, query.from, query.to).await?,
    ))
}

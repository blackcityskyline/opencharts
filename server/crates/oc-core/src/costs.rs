//! Cost profiles: what a fill costs and where each number came from
//! (docs/ROADMAP.md → 56.2, moved here by 67.3).
//!
//! The rules, the built-in default and the condition a symbol is in at one
//! instant are pure: a profile is a named set of numbers per symbol (or class
//! of symbols) and per condition. A condition with no row falls back to the
//! symbol's `normal` row and the caller says so. The database, the recorded
//! spread and the HTTP surface stay in `ocd::costs`.

use chrono::{TimeZone, Timelike, Utc};
use serde::{Deserialize, Serialize};

use crate::sessions::Sessions;
/// The built-in profile's id on the wire. An account stores `""` instead.
pub const DEFAULT_PROFILE: &str = "default";

pub const CONDITIONS: [&str; 5] = ["normal", "red_news", "news", "rollover", "session_open"];
pub const CLASSES: [&str; 6] = ["fx_major", "fx_cross", "metal", "index", "crypto", "other"];

const MAJORS: [&str; 7] = [
    "EURUSD", "GBPUSD", "USDJPY", "USDCHF", "USDCAD", "AUDUSD", "NZDUSD",
];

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
    pub fn check(&self) -> Result<(), String> {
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
    "16:55".to_owned()
}
fn default_rollover_to() -> String {
    "17:05".to_owned()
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
    pub fn check(&self) -> Result<(), String> {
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

pub fn minute_of_day(value: &str) -> Option<u16> {
    let (hours, minutes) = value.trim().split_once(':')?;
    let hours: u16 = hours.parse().ok()?;
    let minutes: u16 = minutes.parse().ok()?;
    (hours < 24 && minutes < 60).then_some(hours * 60 + minutes)
}

/// One calendar event as the condition rule reads it. The calendar module
/// keeps its own row; this is the view classification needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarketEvent {
    pub ts: i64,
    pub currency: String,
    pub impact: String,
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
    events: &[MarketEvent],
    sessions: &Sessions,
    symbol: &str,
    ts: i64,
) -> &'static str {
    let relevant = |event: &&MarketEvent, before: i64, after: i64| {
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
    // The rollover window is written in the market's own clock: 17:00 New
    // York, DST aware, the same anchor the swap charges by (70.16, finding 12).
    let minute = Utc
        .timestamp_opt(ts, 0)
        .single()
        .map(|utc| utc.with_timezone(&chrono_tz::America::New_York))
        .map(|local| i64::from(local.hour()) * 60 + i64::from(local.minute()))
        .unwrap_or_else(|| ts.rem_euclid(86_400) / 60);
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

/// The currency a symbol is quoted in, when its id says so: `EUR_USD`,
/// `NAS100_USD` and `EURUSD` all end with it. A digit-only id (`US30`,
/// `GER40`) needs the table. ponytail: a fixed table; a full mapping would
/// come from the venue's instrument spec when one is loaded.
pub fn quoted_in(symbol: &str) -> Option<String> {
    let id: String = base_id(symbol)
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect();
    if id.len() >= 6 {
        if id.ends_with("USDT") || id.ends_with("USDC") {
            return Some(id[id.len() - 4..].to_owned());
        }
        let quote = &id[id.len() - 3..];
        if quote.chars().all(|c| c.is_ascii_alphabetic()) {
            return Some(quote.to_owned());
        }
    }
    let mapped = match id.as_str() {
        "US30" | "NAS100" | "SPX500" | "US500" => "USD",
        "GER40" | "DE30" => "EUR",
        "UK100" => "GBP",
        "JP225" => "JPY",
        _ => return None,
    };
    Some(mapped.to_owned())
}

/// Whether a calendar event's currency is one the symbol is exposed to. A
/// six-letter pair names both; a digit id (`NAS100`, `GER40`) names neither,
/// so the common indices are mapped.
fn currency_matches(symbol: &str, currency: &str) -> bool {
    let id = base_id(symbol);
    let currency = currency.trim().to_ascii_uppercase();
    if currency.is_empty() {
        return false;
    }
    id.contains(&currency) || quoted_in(symbol).is_some_and(|quote| quote == currency)
}

/// The symbol without its venue or perpetual suffix, uppercased: the form a
/// profile rule is written in.
pub fn base_id(symbol: &str) -> String {
    symbol
        .trim()
        .rsplit_once(':')
        .map_or(symbol.trim(), |(_, id)| id)
        .trim_end_matches(".P")
        .to_ascii_uppercase()
}

/// The spelling every gate compares symbols in: no venue prefix, no `_` or
/// `-`, upper case. `EURUSD`, `EUR_USD` and `ctrader:EURUSD` are one symbol.
pub fn canonical_symbol(symbol: &str) -> String {
    base_id(symbol).replace(['_', '-'], "")
}

/// The rule a symbol's cost comes from: its own base id first, then its class.
/// Both sides are reduced to the base id, because the rule is written
/// `EURUSD` and the order arrives as `ctrader:EUR_USD` (70.3).
pub fn pick<'a>(rules: &'a [Rule], symbol: &str, condition: &str) -> Option<&'a Rule> {
    // The venue writes `EUR_USD` and the terminal id is `EURUSD`; the
    // underscore is the only spelling difference inside a base id (57.8).
    let id = base_id(symbol).replace('_', "");
    let class = format!("class:{}", class_of(symbol));
    rules
        .iter()
        .find(|rule| rule.condition == condition && base_id(&rule.target).replace('_', "") == id)
        .or_else(|| {
            rules.iter().find(|rule| {
                rule.condition == condition && rule.target.trim().eq_ignore_ascii_case(&class)
            })
        })
}

pub fn zero_rule(target: &str, condition: &str) -> Rule {
    Rule {
        target: target.to_owned(),
        condition: condition.to_owned(),
        spread_pips: 0.0,
        commission_per_lot: 0.0,
        swap: true,
        slippage_pips: 0.0,
    }
}

pub fn median(sorted: &[f64]) -> f64 {
    let mid = sorted.len() / 2;
    if sorted.len().is_multiple_of(2) {
        (sorted[mid - 1] + sorted[mid]) / 2.0
    } else {
        sorted[mid]
    }
}

/// Nearest-rank p90: the smallest sample at or above the 90th percentile.
pub fn p90(sorted: &[f64]) -> f64 {
    let rank = ((sorted.len() as f64) * 0.9).ceil() as usize;
    sorted[rank.saturating_sub(1).min(sorted.len() - 1)]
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

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> ConditionSettings {
        ConditionSettings::default()
    }

    /// 56.2: a high-impact release outranks an ordinary item, which outranks
    /// the rollover window and a session's first minutes.
    #[test]
    fn the_condition_precedence_is_high_then_news_then_rollover() {
        let sessions = Sessions::defaults();
        // 2024-03-08 22:00 UTC: 17:00 in New York, the default rollover
        // window (16:55–17:05 local).
        let ts = 1_709_935_200;
        let rollover = condition_at(&settings(), &[], &sessions, "EURUSD", ts);
        assert_eq!(rollover, "rollover");
        let high = MarketEvent {
            ts,
            currency: "USD".to_owned(),
            impact: "high".to_owned(),
        };
        assert_eq!(
            condition_at(&settings(), &[high], &sessions, "EURUSD", ts),
            "red_news"
        );
        let low = MarketEvent {
            ts,
            currency: "USD".to_owned(),
            impact: "low".to_owned(),
        };
        assert_eq!(
            condition_at(&settings(), &[low], &sessions, "EURUSD", ts),
            "news"
        );
        // A holiday names the currency but is never a spread condition.
        let holiday = MarketEvent {
            ts,
            currency: "USD".to_owned(),
            impact: "holiday".to_owned(),
        };
        assert_eq!(
            condition_at(&settings(), &[holiday], &sessions, "EURUSD", ts),
            "rollover"
        );
    }

    /// 56.2: the class rules of a symbol, including the venue prefix and the
    /// perpetual suffix, and the pip-per-class default.
    #[test]
    fn a_symbol_is_costed_by_its_class() {
        assert_eq!(class_of("ctrader:EURUSD"), "fx_major");
        assert_eq!(class_of("EUR_GBP"), "fx_cross");
        assert_eq!(class_of("XAU_USD"), "metal");
        assert_eq!(class_of("NAS100_USD"), "index");
        assert_eq!(class_of("binance:BTCUSDT.P"), "crypto");
        assert_eq!(class_of("???"), "other");
        // The default profile carries one row per class and condition.
        let rules = default_rules();
        assert_eq!(rules.len(), CLASSES.len() * CONDITIONS.len());
        let picked = pick(&rules, "EURUSD", "normal").expect("a class row");
        assert_eq!(picked.spread_pips, 1.0);
        assert_eq!(median(&[1.0, 2.0, 3.0, 4.0]), 2.5);
        assert_eq!(p90(&[1.0, 2.0, 3.0, 4.0]), 4.0);
    }

    /// 70.3: a rule is written in the base id (`EURUSD`), while the order
    /// carries the venue form (`ctrader:EUR_USD`) or the terminal id. The
    /// lookup used the raw name, so the rule never matched and the order paid
    /// the class default instead.
    #[test]
    fn a_rule_matches_the_symbol_through_its_base_id() {
        let rules = vec![
            Rule {
                target: "EURUSD".to_owned(),
                condition: "normal".to_owned(),
                spread_pips: 7.0,
                commission_per_lot: 3.0,
                swap: false,
                slippage_pips: 0.5,
            },
            Rule {
                target: "BTCUSDT".to_owned(),
                condition: "normal".to_owned(),
                spread_pips: 9.0,
                commission_per_lot: 0.0,
                swap: true,
                slippage_pips: 0.0,
            },
        ];
        for symbol in ["EURUSD", "eur_usd", "ctrader:EURUSD", "oanda:EUR_USD"] {
            let picked = pick(&rules, symbol, "normal").expect(symbol);
            assert_eq!(picked.spread_pips, 7.0, "{symbol}");
        }
        for symbol in ["BTCUSDT", "binance:BTCUSDT", "binance:BTCUSDT.P"] {
            let picked = pick(&rules, symbol, "normal").expect(symbol);
            assert_eq!(picked.spread_pips, 9.0, "{symbol}");
        }
        // A rule whose own target carries the venue prefix matches too.
        let prefixed = vec![Rule {
            target: "binance:BTCUSDT".to_owned(),
            condition: "normal".to_owned(),
            spread_pips: 4.0,
            commission_per_lot: 0.0,
            swap: true,
            slippage_pips: 0.0,
        }];
        assert_eq!(
            pick(&prefixed, "BTCUSDT", "normal")
                .expect("base id")
                .spread_pips,
            4.0
        );
    }
}

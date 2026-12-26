//! cTrader payload parsing and symbol mapping (docs/ROADMAP.md -> 31.x, 57.3, 67.4).

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::Value;

use crate::oanda::{Candle, Instrument, Symbol};
use crate::stepper::Anchor;

/// `ProtoOASymbolDistanceType.SYMBOL_DISTANCE_IN_PERCENTAGE`; `…IN_POINTS` is 1.
pub const DISTANCE_IN_PERCENTAGE: i64 = 2;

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
    pub fn lot_rules(&self) -> crate::sizing::LotRules {
        let per_lot = |cents: i64| {
            if self.lot_size > 0 && cents > 0 {
                cents as f64 / self.lot_size as f64
            } else {
                0.0
            }
        };
        crate::sizing::LotRules {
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

pub fn json_array<'a>(body: &'a Value, key: &str) -> &'a [Value] {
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
    let market_hours = (!info.schedule.is_empty()).then(|| crate::broker::MarketHours {
        schedule: info.schedule.clone(),
        timezone: info.schedule_time_zone.clone(),
        holidays: info
            .holidays
            .iter()
            .map(|holiday| crate::broker::MarketHoliday {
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
pub const MAX_TO_MS: i64 = 2_147_483_646_000;

/// What the terminal needs from cTrader: instruments, candles and the spots
/// stream (docs/CTRADER.md → messages).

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
        assert_eq!(rules.lot_step, crate::sizing::DEFAULT_LOT_STEP);
        assert_eq!(rules.min_lot, crate::sizing::DEFAULT_MIN_LOT);
        assert_eq!(rules.max_lot, crate::sizing::DEFAULT_MAX_LOT);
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

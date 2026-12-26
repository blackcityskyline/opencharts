//! Journal CSV import parser and column mapping (docs/ROADMAP.md -> 42.13, 67.4).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Mapping {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub side: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lots: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub closed: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pnl: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commission: Option<String>,
}

impl Mapping {
    pub fn is_complete(&self) -> bool {
        self.time.is_some()
            && self.symbol.is_some()
            && self.side.is_some()
            && self.lots.is_some()
            && self.entry.is_some()
    }

    pub fn fields(&self) -> Vec<(String, Option<String>)> {
        vec![
            ("time".to_owned(), self.time.clone()),
            ("symbol".to_owned(), self.symbol.clone()),
            ("side".to_owned(), self.side.clone()),
            ("lots".to_owned(), self.lots.clone()),
            ("entry".to_owned(), self.entry.clone()),
            ("exit".to_owned(), self.exit.clone()),
            ("closed".to_owned(), self.closed.clone()),
            ("pnl".to_owned(), self.pnl.clone()),
            ("commission".to_owned(), self.commission.clone()),
        ]
    }
}

/// The generic preset's shape: the header row, lower-cased and trimmed.
pub fn shape_of(headers: &[String]) -> String {
    headers
        .iter()
        .map(|header| header.trim().to_lowercase())
        .collect::<Vec<_>>()
        .join(",")
}

/// Split one CSV document. The last empty line is not a row.
pub fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if quoted {
            match ch {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => quoted = false,
                other => field.push(other),
            }
            continue;
        }
        match ch {
            '"' if field.is_empty() => quoted = true,
            ',' => row.push(std::mem::take(&mut field)),
            '\r' if chars.peek() == Some(&'\n') => {
                chars.next();
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            '\n' => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            other => field.push(other),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows.retain(|row| row.iter().any(|cell| !cell.trim().is_empty()));
    rows
}

pub fn column(headers: &[String], name: &Option<String>) -> Option<usize> {
    let name = name.as_deref()?.trim();
    headers
        .iter()
        .position(|header| header.trim().eq_ignore_ascii_case(name))
}

pub fn guess(headers: &[String]) -> Mapping {
    let find = |aliases: &[&str]| {
        aliases
            .iter()
            .find_map(|alias| column(headers, &Some((*alias).to_owned())))
            .map(|index| headers[index].trim().to_owned())
    };
    Mapping {
        time: find(&["time", "date", "opened_at", "opened", "open_time"]),
        symbol: find(&["symbol", "instrument", "ticker", "pair"]),
        side: find(&["side", "type", "direction"]),
        lots: find(&["lots", "volume", "size", "qty", "quantity"]),
        entry: find(&["entry", "entry_price", "open", "open_price", "price"]),
        exit: find(&["exit", "exit_price", "close", "close_price"]),
        closed: find(&["closed", "close_time", "closed_at", "exit_time"]),
        pnl: find(&["pnl", "profit", "net", "profit_loss"]),
        commission: find(&["commission", "fee", "fees", "comm"]),
    }
}

pub fn parse_time(raw: &str) -> Option<i64> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    if let Ok(number) = raw.parse::<i64>() {
        return Some(if number > 10_000_000_000 {
            number / 1000
        } else {
            number
        });
    }
    if let Ok(value) = chrono::DateTime::parse_from_rfc3339(raw) {
        return Some(value.timestamp());
    }
    for format in [
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M",
        "%Y-%m-%d",
        "%d.%m.%Y %H:%M:%S",
        "%d.%m.%Y %H:%M",
        "%d.%m.%Y",
    ] {
        if let Ok(value) = chrono::NaiveDateTime::parse_from_str(raw, format) {
            return Some(value.and_utc().timestamp());
        }
        if let Ok(value) = chrono::NaiveDate::parse_from_str(raw, format) {
            return value
                .and_hms_opt(0, 0, 0)
                .map(|value| value.and_utc().timestamp());
        }
    }
    None
}

pub fn parse_side(raw: &str) -> Option<&'static str> {
    match raw.trim().to_lowercase().as_str() {
        "buy" | "b" | "long" | "l" => Some("buy"),
        "sell" | "s" | "short" => Some("sell"),
        _ => None,
    }
}

pub fn decimal_places(raw: &str) -> u32 {
    let raw = raw.trim().trim_start_matches(['+', '-']);
    let (mantissa, exponent) = match raw.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => {
            let Ok(exponent) = exponent.parse::<i32>() else {
                return 0;
            };
            (mantissa, exponent)
        }
        None => (raw, 0),
    };
    let fraction = mantissa
        .split(['.', ','])
        .nth(1)
        .unwrap_or_default()
        .trim_end_matches('0');
    let places = fraction.len() as i32 - exponent;
    places.clamp(0, 12) as u32
}

/// A finite number from a CSV cell; `NaN` and `inf` are not prices or money.
pub fn finite(raw: &str) -> Option<f64> {
    raw.trim()
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
}

/// A price-only CSV has no symbol spec, so the tick size is the finest
/// fraction the file itself shows, capped at 1e-8.
pub fn tick_size(entry: &str, exit: &str) -> f64 {
    let places = decimal_places(entry).max(decimal_places(exit)).clamp(0, 8);
    10f64.powi(-(places as i32))
}

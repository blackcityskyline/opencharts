//! Economic calendar parsing and models (docs/ROADMAP.md -> 46.1, 67.4).
//!
//! Pure parsing and event identity; the network, database and scheduling live
//! in `ocd::calendar`, which re-exports these items.

use chrono::DateTime;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const THIS_WEEK: &str = "https://nfs.faireconomy.media/ff_calendar_thisweek.json";
pub const NEXT_WEEK: &str = "https://nfs.faireconomy.media/ff_calendar_nextweek.json";
pub const MONTH_URL: &str = "https://www.forexfactory.com/calendar?month=";
pub const AGENT: &str = "opencharts-calendar/0.1 (+self-hosted terminal; one request at a time)";
/// The same feed is never read twice inside this many seconds.
pub const MIN_GAP_SECS: i64 = 60;
/// A 429 or 403 stops the calendar job for an hour.
pub const BACKOFF_SECS: i64 = 60 * 60;
/// `GET /api/calendar` refuses a wider span.
pub const MAX_SPAN_SECS: i64 = 31 * 24 * 60 * 60;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarEvent {
    pub id: String,
    pub ts: i64,
    pub ts_kind: String,
    pub currency: String,
    pub title: String,
    pub impact: String,
    pub forecast: String,
    pub previous: String,
    pub actual: String,
    pub source: String,
}

fn text(value: Option<&Value>) -> String {
    value
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned()
}

fn impact_of(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "low" => Some("low"),
        "medium" => Some("medium"),
        "high" => Some("high"),
        "holiday" => Some("holiday"),
        _ => None,
    }
}

/// `ts|currency|title` hashed, so a re-published feed updates its own row.
pub fn event_id(ts: i64, currency: &str, title: &str) -> String {
    sha256_hex(format!("{ts}|{currency}|{title}").as_bytes())
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut bytes = bytes.to_vec();
    let bit_len = (bytes.len() as u64) * 8;
    bytes.push(0x80);
    while bytes.len() % 64 != 56 {
        bytes.push(0);
    }
    bytes.extend_from_slice(&bit_len.to_be_bytes());
    let mut hash: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    for chunk in bytes.as_chunks::<64>().0 {
        let mut words = [0u32; 64];
        for (index, word) in words.iter_mut().take(16).enumerate() {
            let at = index * 4;
            *word = u32::from_be_bytes([chunk[at], chunk[at + 1], chunk[at + 2], chunk[at + 3]]);
        }
        for index in 16..64 {
            let w15 = words[index - 15];
            let w2 = words[index - 2];
            let s0 = w15.rotate_right(7) ^ w15.rotate_right(18) ^ (w15 >> 3);
            let s1 = w2.rotate_right(17) ^ w2.rotate_right(19) ^ (w2 >> 10);
            words[index] = words[index - 16]
                .wrapping_add(s0)
                .wrapping_add(words[index - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = hash;
        for index in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[index])
                .wrapping_add(words[index]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        for (slot, delta) in hash.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *slot = slot.wrapping_add(delta);
        }
    }
    hash.iter().map(|word| format!("{word:08x}")).collect()
}

fn parse_date(raw: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|at| at.timestamp())
}

fn event(ts: i64, currency: &str, title: &str, impact: &str, source: &str) -> CalendarEvent {
    CalendarEvent {
        id: event_id(ts, currency, title),
        ts,
        ts_kind: "time".to_owned(),
        currency: currency.to_owned(),
        title: title.to_owned(),
        impact: impact.to_owned(),
        forecast: String::new(),
        previous: String::new(),
        actual: String::new(),
        source: source.to_owned(),
    }
}

/// The weekly feed: `[{title, country, date, impact, forecast, previous}]`.
/// `country` is the currency, or `All` for events that concern every market.
pub fn parse_feed(body: &str) -> Result<Vec<CalendarEvent>, String> {
    let rows: Vec<Value> = serde_json::from_str(body)
        .map_err(|_| "the calendar feed answered with something that is not JSON".to_owned())?;
    let mut events = Vec::new();
    for row in &rows {
        let title = text(row.get("title"));
        let currency = text(row.get("country"));
        let at = parse_date(&text(row.get("date")));
        let impact = impact_of(&text(row.get("impact")));
        let (Some(at), Some(impact)) = (at, impact) else {
            continue;
        };
        if title.is_empty() || currency.is_empty() {
            continue;
        }
        let mut parsed = event(at, &currency, &title, impact, "week");
        parsed.forecast = text(row.get("forecast"));
        parsed.previous = text(row.get("previous"));
        events.push(parsed);
    }
    if events.is_empty() && !rows.is_empty() {
        return Err(
            "the calendar feed has an unexpected shape: no entry has a title, currency, date and impact"
                .to_owned(),
        );
    }
    events.sort_by(|a, b| a.ts.cmp(&b.ts).then_with(|| a.title.cmp(&b.title)));
    Ok(events)
}

/// The site's own word for a time that is not a clock. The month page marks
/// these with `timeMasked`; `All Day` is a whole-day event, anything else
/// (`Tentative`, `Day 1`, `Oct data`) is tentative.
pub fn masked_kind(label: &str) -> &'static str {
    if label.to_ascii_lowercase().contains("all day") {
        "all_day"
    } else {
        "tentative"
    }
}

/// `dec.2026`, the spelling the site's own month links use.
pub fn month_url(month: u32, year: i32) -> String {
    const NAMES: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let name = NAMES[(month.clamp(1, 12) - 1) as usize];
    format!("{MONTH_URL}{name}.{year}")
}

pub fn month_of(ts: i64) -> (i32, u32) {
    let at = DateTime::from_timestamp(ts, 0).unwrap_or_default();
    use chrono::Datelike;
    (at.year(), at.month())
}

/// The index just past the array that starts at `start`, balancing brackets
/// outside strings.
fn array_end(text: &str, start: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut depth = 0_i32;
    let mut in_string = false;
    let mut index = start;
    while index < bytes.len() {
        let byte = bytes[index];
        if in_string {
            if byte == b'\\' {
                index += 2;
                continue;
            }
            if byte == b'"' {
                in_string = false;
            }
        } else if byte == b'"' {
            in_string = true;
        } else if byte == b'[' {
            depth += 1;
        } else if byte == b']' {
            depth -= 1;
            if depth == 0 {
                return Some(index + 1);
            }
        }
        index += 1;
    }
    None
}

/// The month page's events. A bot check or a site change is an error, never a
/// silent empty month.
pub fn parse_month_page(html: &str) -> Result<Vec<CalendarEvent>, String> {
    const STATE: &str = "calendarComponentStates[1] = {";
    let state = html.find(STATE).ok_or_else(|| {
        "the page has no calendar data (a bot check, or the site changed)".to_owned()
    })?;
    let days = html[state..]
        .find("days: [")
        .map(|offset| state + offset + "days: [".len() - 1)
        .ok_or_else(|| "the page has no calendar days".to_owned())?;
    let end =
        array_end(html, days).ok_or_else(|| "the calendar days array never ends".to_owned())?;
    let list: Vec<Value> = serde_json::from_str(&html[days..end])
        .map_err(|_| "the calendar days array is not JSON".to_owned())?;

    let mut events = Vec::new();
    for day in &list {
        let Some(rows) = day.get("events").and_then(Value::as_array) else {
            continue;
        };
        for row in rows {
            let title = text(row.get("name"));
            let currency = text(row.get("currency"));
            let at = row.get("dateline").and_then(Value::as_i64);
            let impact = impact_of(&text(row.get("impactName")));
            let (Some(at), Some(impact)) = (at, impact) else {
                continue;
            };
            if title.is_empty() || currency.is_empty() {
                continue;
            }
            let masked = row.get("timeMasked").and_then(Value::as_bool) == Some(true);
            let label = text(row.get("timeLabel"));
            let mut event = event(at, &currency, &title, impact, "month");
            event.ts_kind = if masked {
                masked_kind(&label).to_owned()
            } else {
                "time".to_owned()
            };
            event.forecast = text(row.get("forecast"));
            event.previous = text(row.get("previous"));
            event.actual = text(row.get("actual"));
            events.push(event);
        }
    }
    if events.is_empty() {
        return Err("the page's calendar has no events".to_owned());
    }
    events.sort_by(|a, b| a.ts.cmp(&b.ts).then_with(|| a.title.cmp(&b.title)));
    Ok(events)
}

/// `2020-01` → `(2020, 1)`; `now` means the UTC month containing `now_secs`.
pub fn parse_month_arg_at(text: &str, now_secs: i64) -> Result<(i32, u32), String> {
    if text.trim().eq_ignore_ascii_case("now") {
        return Ok(month_of(now_secs));
    }
    let (year, month) = text
        .trim()
        .split_once('-')
        .ok_or_else(|| format!("`{text}` is not `YYYY-MM`"))?;
    let year: i32 = year.parse().map_err(|_| format!("`{text}` has no year"))?;
    let month: u32 = month
        .parse()
        .map_err(|_| format!("`{text}` has no month"))?;
    if !(1..=12).contains(&month) || !(1970..=9999).contains(&year) {
        return Err(format!("`{text}` is not a real month"));
    }
    Ok((year, month))
}

/// Months from `from` to `to` inclusive, oldest first.
pub fn months_between(from: (i32, u32), to: (i32, u32)) -> Vec<(i32, u32)> {
    let first = from.0 * 12 + from.1 as i32 - 1;
    let last = to.0 * 12 + to.1 as i32 - 1;
    (first..=last)
        .map(|index| (index.div_euclid(12), (index.rem_euclid(12) + 1) as u32))
        .collect()
}

pub fn month_key(year: i32, month: u32) -> String {
    format!("{year:04}-{month:02}")
}

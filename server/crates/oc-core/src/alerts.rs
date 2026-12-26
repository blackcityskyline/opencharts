//! Line-crossing alerts, ported byte-for-byte from
//! `src/lib/chart-plugins/drawing-tools/line-alerts.ts`.
//!
//! The browser keeps running the same maths for its in-session toast until
//! 20.3; the server (20.2) evaluates the same drawings with every tab closed.
//! `server/fixtures/line-alerts.json` is read by both test suites.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// Seconds before the same drawing may fire again (same as the browser).
pub const REFIRE_COOLDOWN_SEC: i64 = 30;

/// The alert-relevant subset of a `DrawingLine`. Unknown fields are ignored, so
/// the server can deserialize the browser's full drawing objects.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DrawingLine {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub price: f64,
    #[serde(default)]
    pub price2: Option<f64>,
    #[serde(default)]
    pub time: Option<f64>,
    #[serde(default)]
    pub time2: Option<f64>,
    #[serde(default)]
    pub alert_enabled: bool,
    #[serde(default)]
    pub alert_message: Option<String>,
}

/// Price of an alert-enabled line at `time_sec`, or `None` if it cannot cross.
pub fn line_price_at(line: &DrawingLine, time_sec: f64) -> Option<f64> {
    if !line.alert_enabled {
        return None;
    }
    match line.kind.as_str() {
        "horizontal" => Some(line.price),
        "trendline" => {
            let time = line.time?;
            let time2 = line.time2?;
            let price2 = line.price2?;
            let dt = time2 - time;
            if dt == 0.0 {
                return None;
            }
            let slope = (price2 - line.price) / dt;
            Some(line.price + slope * (time_sec - time))
        }
        _ => None,
    }
}

/// Drawings whose line the mid price just crossed between `prev_mid` and `mid`,
/// debounced per drawing through `fired_at` (mutated in place).
pub fn detect_crossings<'a>(
    drawings: &'a [DrawingLine],
    prev_mid: f64,
    mid: f64,
    now_sec: i64,
    fired_at: &mut HashMap<String, i64>,
) -> Vec<&'a DrawingLine> {
    let mut fired = Vec::new();
    for drawing in drawings {
        let Some(price) = line_price_at(drawing, now_sec as f64) else {
            continue;
        };
        if (prev_mid < price) == (mid < price) {
            continue; // no straddle → no cross
        }
        if now_sec - fired_at.get(&drawing.id).copied().unwrap_or(0) < REFIRE_COOLDOWN_SEC {
            continue;
        }
        fired_at.insert(drawing.id.clone(), now_sec);
        fired.push(drawing);
    }
    fired
}

/// Prefix of the kv entry that stores one symbol's drawings.
pub const DRAWING_PREFIX: &str = "oc_drawings_";

/// One fired alert, as `/api/alerts/events` and `/ws` report it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AlertEvent {
    pub id: i64,
    pub symbol: String,
    pub kind: String,
    pub price: f64,
    pub ts: i64,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script_version: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bar_time: Option<i64>,
}

/// Keyboard-to-instrument: `oc_drawings_EURUSD` → `EURUSD`.
pub fn drawing_symbol(key: &str) -> Option<String> {
    key.strip_prefix(DRAWING_PREFIX)
        .map(str::trim)
        .filter(|symbol| !symbol.is_empty())
        .map(str::to_owned)
}

/// One bad drawing must not disable the alerts of its siblings: parse the
/// list, then each item, returning the skipped ids with their parse errors.
pub type ParsedDrawings = (Vec<DrawingLine>, Vec<(String, String)>);

pub fn parse_drawings(value: &str) -> Option<ParsedDrawings> {
    let items: Vec<serde_json::Value> = serde_json::from_str(value).ok()?;
    let mut drawings = Vec::with_capacity(items.len());
    let mut skipped = Vec::new();
    for item in items {
        let id = item
            .get("id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("<no id>")
            .to_owned();
        match serde_json::from_value::<DrawingLine>(item) {
            Ok(drawing) => drawings.push(drawing),
            Err(error) => skipped.push((id, error.to_string())),
        }
    }
    Some((drawings, skipped))
}

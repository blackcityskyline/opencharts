//! Line-crossing alerts, ported byte-for-byte from
//! `src/lib/chart-plugins/drawing-tools/line-alerts.ts`.
//!
//! The browser keeps running the same maths for its in-session toast until
//! 20.3; the server (20.2) evaluates the same drawings with every tab closed.
//! `server/fixtures/line-alerts.json` is read by both test suites.

use std::collections::HashMap;

use serde::Deserialize;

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

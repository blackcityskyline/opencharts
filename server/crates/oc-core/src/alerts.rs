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
    pub time3: Option<f64>,
    #[serde(default)]
    pub price3: Option<f64>,
    #[serde(default)]
    pub alert_enabled: bool,
    #[serde(default)]
    pub alert_message: Option<String>,
    /// Optional condition: crossUp, crossDown, enter or leave. Absent keeps
    /// the base behaviour: both crossings for lines, enter for shapes.
    #[serde(default)]
    pub alert_condition: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AlertCondition {
    CrossUp,
    CrossDown,
    Enter,
    Leave,
}

impl AlertCondition {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CrossUp => "crossUp",
            Self::CrossDown => "crossDown",
            Self::Enter => "enter",
            Self::Leave => "leave",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "crossUp" | "cross_up" | "cross-up" => Some(Self::CrossUp),
            "crossDown" | "cross_down" | "cross-down" => Some(Self::CrossDown),
            "enter" | "entered" => Some(Self::Enter),
            "leave" | "left" => Some(Self::Leave),
            _ => None,
        }
    }
}

/// One geometry event detected between two prices.
#[derive(Debug, Clone)]
pub struct FiredAlert<'a> {
    pub drawing: &'a DrawingLine,
    pub condition: AlertCondition,
    /// The boundary crossed (or the mid when inside a shape).
    pub price: f64,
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

fn slope_and_price(drawing: &DrawingLine, time_sec: f64) -> Option<f64> {
    let time = drawing.time?;
    let time2 = drawing.time2?;
    let price2 = drawing.price2?;
    let dt = time2 - time;
    if dt == 0.0 {
        return None;
    }
    Some(drawing.price + (price2 - drawing.price) / dt * (time_sec - time))
}

/// The lower and upper price boundary of an alert-enabled drawing at `time_sec`.
pub fn geometry_bounds(drawing: &DrawingLine, time_sec: f64) -> Option<(f64, f64)> {
    if !drawing.alert_enabled {
        return None;
    }
    match drawing.kind.as_str() {
        "horizontal" => Some((drawing.price, drawing.price)),
        "trendline" => slope_and_price(drawing, time_sec).map(|price| (price, price)),
        "rectangle" => {
            let low = drawing.price.min(drawing.price2?);
            let high = drawing.price.max(drawing.price2?);
            if let (Some(start), Some(end)) = (drawing.time, drawing.time2) {
                let from = start.min(end);
                let to = start.max(end);
                if time_sec < from || time_sec > to {
                    return None;
                }
            }
            Some((low, high))
        }
        "channel" => {
            let upper = slope_and_price(drawing, time_sec)?;
            let time = drawing.time?;
            let time2 = drawing.time2?;
            let lower = if let (Some(time3), Some(price3)) = (drawing.time3, drawing.price3) {
                let dt = time2 - time;
                if dt == 0.0 {
                    return None;
                }
                let slope = (drawing.price2? - drawing.price) / dt;
                price3 + slope * (time_sec - time3)
            } else {
                return None;
            };
            let (from, to) = (
                drawing
                    .time
                    .unwrap_or(f64::NEG_INFINITY)
                    .min(drawing.time2.unwrap_or(f64::INFINITY)),
                drawing
                    .time
                    .unwrap_or(f64::NEG_INFINITY)
                    .max(drawing.time2.unwrap_or(f64::INFINITY)),
            );
            if time_sec < from || time_sec > to {
                return None;
            }
            Some((upper.min(lower), upper.max(lower)))
        }
        _ => None,
    }
}

fn allowed_condition(drawing: &DrawingLine, fired: AlertCondition) -> bool {
    let is_line = matches!(drawing.kind.as_str(), "horizontal" | "trendline");
    match drawing.alert_condition.as_deref() {
        None | Some("cross") | Some("both") => {
            if is_line {
                true
            } else {
                fired == AlertCondition::Enter
            }
        }
        Some(value) => match AlertCondition::parse(value) {
            Some(wanted) => wanted == fired,
            None => false,
        },
    }
}

/// Detect line crossings and shape enter/leave events between two mids.
pub fn detect_events<'a>(
    drawings: &'a [DrawingLine],
    prev_mid: f64,
    mid: f64,
    now_sec: i64,
    fired_at: &mut HashMap<String, i64>,
) -> Vec<FiredAlert<'a>> {
    let mut fired = Vec::new();
    for drawing in drawings {
        let Some((low, high)) = geometry_bounds(drawing, now_sec as f64) else {
            continue;
        };
        let (condition, price) = if (low - high).abs() < f64::EPSILON {
            // Keep the line-crossing test exactly as the 20.2 base had it.
            if (prev_mid < low) == (mid < low) {
                continue;
            }
            let up = mid >= low;
            (
                if up {
                    AlertCondition::CrossUp
                } else {
                    AlertCondition::CrossDown
                },
                low,
            )
        } else {
            let prev_inside = (low..=high).contains(&prev_mid);
            let mid_inside = (low..=high).contains(&mid);
            if prev_inside == mid_inside {
                continue;
            }
            if mid_inside {
                let price = if prev_mid < low {
                    low
                } else if prev_mid > high {
                    high
                } else {
                    mid
                };
                (AlertCondition::Enter, price)
            } else {
                let price = if mid < low {
                    low
                } else if mid > high {
                    high
                } else {
                    mid
                };
                (AlertCondition::Leave, price)
            }
        };
        if !allowed_condition(drawing, condition) {
            continue;
        }
        if now_sec - fired_at.get(&drawing.id).copied().unwrap_or(0) < REFIRE_COOLDOWN_SEC {
            continue;
        }
        fired_at.insert(drawing.id.clone(), now_sec);
        fired.push(FiredAlert {
            drawing,
            condition,
            price,
        });
    }
    fired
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
    detect_events(drawings, prev_mid, mid, now_sec, fired_at)
        .into_iter()
        .filter(|event| {
            matches!(
                event.condition,
                AlertCondition::CrossUp | AlertCondition::CrossDown
            )
        })
        .map(|event| event.drawing)
        .collect()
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
    #[serde(default)]
    pub drawing_id: String,
    #[serde(default = "default_condition")]
    pub condition: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script_version: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bar_time: Option<i64>,
}

fn default_condition() -> String {
    "cross".to_owned()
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

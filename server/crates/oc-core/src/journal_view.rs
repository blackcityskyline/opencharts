//! Journal text labels and chart view-state bounding (docs/ROADMAP.md -> 42.7, 67.5).

use serde_json::{json, Value};

use crate::broker::Side;
use crate::journal::FillKind;

pub fn side_text(side: Side) -> &'static str {
    match side {
        Side::Buy => "buy",
        Side::Sell => "sell",
    }
}

pub fn status_text(status: crate::journal::TradeStatus) -> &'static str {
    match status {
        crate::journal::TradeStatus::Open => "open",
        crate::journal::TradeStatus::Closed => "closed",
    }
}

pub fn fill_kind_text(kind: FillKind) -> &'static str {
    match kind {
        FillKind::Entry => "entry",
        FillKind::Add => "add",
        FillKind::Partial => "partial",
        FillKind::Exit => "exit",
    }
}

/// 256 KB, as 42.7 says. A larger state keeps the newest drawings and the
/// indicators and is flagged, so a renderer knows the picture is incomplete.
const VIEW_STATE_CAP: usize = 256 * 1024;

pub fn view_state_bytes(state: &Value) -> usize {
    serde_json::to_vec(state)
        .map(|bytes| bytes.len())
        .unwrap_or(0)
}

pub fn fit_view_state(state: &mut Value) {
    if view_state_bytes(state) <= VIEW_STATE_CAP {
        return;
    }
    state["truncated"] = json!(true);
    // Halving per pass, not one item at a time: a 1 MB state is a handful of
    // serialisations instead of thousands.
    for key in ["drawings", "indicators"] {
        while view_state_bytes(state) > VIEW_STATE_CAP {
            let Some(list) = state[key].as_array_mut() else {
                break;
            };
            if list.is_empty() {
                break;
            }
            let keep = list.len() / 2;
            list.truncate(keep);
        }
    }
    if view_state_bytes(state) > VIEW_STATE_CAP {
        *state = json!({
            "truncated": true,
            "chartType": "candlestick",
            "drawings": [],
            "indicators": [],
        });
    }
}

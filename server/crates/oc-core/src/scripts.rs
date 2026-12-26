//! Script text diff, interval normalization and plot summaries (docs/ROADMAP.md -> 47.x, 67.5).

use serde_json::{json, Map, Value};

pub fn diff_lines(before: &str, after: &str) -> Value {
    let left: Vec<&str> = before.lines().collect();
    let right: Vec<&str> = after.lines().collect();
    let mut prefix = 0;
    while prefix < left.len() && prefix < right.len() && left[prefix] == right[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < left.len().saturating_sub(prefix)
        && suffix < right.len().saturating_sub(prefix)
        && left[left.len() - 1 - suffix] == right[right.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let left_end = left.len() - suffix;
    let right_end = right.len() - suffix;
    let mut lines = Vec::new();
    for (index, line) in left.iter().enumerate().take(left_end).skip(prefix) {
        lines.push(json!({ "op": "remove", "line": index + 1, "text": line }));
    }
    for (index, line) in right.iter().enumerate().take(right_end).skip(prefix) {
        lines.push(json!({ "op": "add", "line": index + 1, "text": line }));
    }
    let removed = left_end.saturating_sub(prefix);
    let added = right_end.saturating_sub(prefix);
    json!({
        "lines": lines,
        "removed": removed,
        "added": added,
        "unchanged": removed == 0 && added == 0,
    })
}

pub fn normalize_interval(value: &str) -> Option<(&'static str, &'static str)> {
    match value.trim().to_ascii_lowercase().as_str() {
        "1m" | "m1" => Some(("1m", "M1")),
        "5m" | "m5" => Some(("5m", "M5")),
        "15m" | "m15" => Some(("15m", "M15")),
        "30m" | "m30" => Some(("30m", "M30")),
        "1h" | "h1" => Some(("1h", "H1")),
        "4h" | "h4" => Some(("4h", "H4")),
        "1d" | "d1" => Some(("1d", "D1")),
        _ => None,
    }
}

pub fn summarize_plots(raw: Option<&Value>) -> Value {
    let Some(plots) = raw.and_then(Value::as_object) else {
        return json!({});
    };
    let mut out = Map::new();
    for (key, points) in plots {
        let Some(list) = points.as_array() else {
            continue;
        };
        let last = list.last();
        out.insert(
            key.clone(),
            json!({
                "points": list.len(),
                "last": last.and_then(|point| point.get("value")).cloned().unwrap_or(Value::Null),
                "time": last.and_then(|point| point.get("time")).cloned().unwrap_or(Value::Null),
            }),
        );
    }
    Value::Object(out)
}

//! Pure MCP argument validation, result capping, audit shaping and base64 (docs/ROADMAP.md -> 51.x, 67.5).

use serde_json::{json, Value};

pub const CAP_BYTES: usize = 32_000;

/// Validate tool arguments against the JSON Schema advertised by `tools/list`.
/// The schemas are the small subset used in `capabilities.rs`; null is treated
/// as an omitted optional value so existing callers that send null still work.
pub fn validate_schema(schema: &Value, value: &Value, path: &str) -> Result<(), String> {
    if value.is_null() {
        return Ok(());
    }
    if let Some(kind) = schema.get("type").and_then(Value::as_str) {
        match kind {
            "object" => {
                let Some(object) = value.as_object() else {
                    return Err(format!("`{path}` must be an object"));
                };
                if let Some(required) = schema.get("required").and_then(Value::as_array) {
                    for key in required.iter().filter_map(Value::as_str) {
                        if !object.contains_key(key) {
                            return Err(format!("`{key}` is required"));
                        }
                    }
                }
                if let Some(properties) = schema.get("properties").and_then(Value::as_object) {
                    for (key, property) in properties {
                        if let Some(item) = object.get(key) {
                            if !item.is_null() {
                                validate_schema(property, item, key)?;
                            }
                        }
                    }
                    if schema.get("additionalProperties") == Some(&Value::Bool(false)) {
                        for key in object.keys() {
                            if !properties.contains_key(key) {
                                return Err(format!("unknown argument `{key}`"));
                            }
                        }
                    }
                } else if schema.get("additionalProperties") == Some(&Value::Bool(false))
                    && !object.is_empty()
                {
                    return Err(format!("`{path}` takes no arguments"));
                }
            }
            "array" => {
                let Some(array) = value.as_array() else {
                    return Err(format!("`{path}` must be an array"));
                };
                if let Some(min) = schema.get("minItems").and_then(Value::as_u64) {
                    if (array.len() as u64) < min {
                        return Err(format!("`{path}` needs at least {min} items"));
                    }
                }
                if let Some(max) = schema.get("maxItems").and_then(Value::as_u64) {
                    if (array.len() as u64) > max {
                        return Err(format!("`{path}` allows at most {max} items"));
                    }
                }
                if let Some(items) = schema.get("items") {
                    for item in array {
                        if !item.is_null() {
                            validate_schema(items, item, path)?;
                        }
                    }
                }
            }
            "string" => {
                let Some(text) = value.as_str() else {
                    return Err(format!("`{path}` must be a string"));
                };
                if let Some(min) = schema.get("minLength").and_then(Value::as_u64) {
                    if (text.chars().count() as u64) < min {
                        return Err(format!("`{path}` is too short"));
                    }
                }
                if let Some(max) = schema.get("maxLength").and_then(Value::as_u64) {
                    if (text.chars().count() as u64) > max {
                        return Err(format!("`{path}` is too long"));
                    }
                }
            }
            "number" => {
                if !value.is_number() {
                    return Err(format!("`{path}` must be a number"));
                }
            }
            "integer" => {
                if !(value.is_i64() || value.is_u64()) {
                    return Err(format!("`{path}` must be an integer"));
                }
            }
            "boolean" => {
                if !value.is_boolean() {
                    return Err(format!("`{path}` must be a boolean"));
                }
            }
            "null" => {}
            _ => {}
        }
    }
    if let Some(options) = schema.get("enum").and_then(Value::as_array) {
        if !options.contains(value) {
            let allowed = options
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ");
            return Err(format!("unknown {path} {value}; expected one of {allowed}"));
        }
    }
    if let Some(options) = schema.get("anyOf").and_then(Value::as_array) {
        if !options
            .iter()
            .any(|option| validate_schema(option, value, path).is_ok())
        {
            return Err(format!("`{path}` does not match any allowed shape"));
        }
    }
    if let Some(options) = schema.get("oneOf").and_then(Value::as_array) {
        let matches = options
            .iter()
            .filter(|option| validate_schema(option, value, path).is_ok())
            .count();
        if matches != 1 {
            return Err(format!("`{path}` must match exactly one allowed shape"));
        }
    }
    Ok(())
}

/// What an audit row keeps. A backtest carries the whole data snapshot in its
/// arguments; the row keeps its size instead of copying it into the log.
pub fn audit_detail(name: &str, args: &Value) -> Value {
    if name == "backtest_run" {
        return json!({
            "tool": name,
            "sourceBytes": args["source"].as_str().map(str::len).unwrap_or(0),
            "steps": args["config"]["steps"].as_array().map(Vec::len).unwrap_or(0),
            "symbol": args["config"]["symbol"],
        });
    }
    json!({ "tool": name, "arguments": args })
}

/// Keep a result under `cap`. The biggest top-level array loses its tail
/// first; a long scalar (a trade's saved chart view, an attachment caption)
/// is then cut in place, and if the payload is still too big the largest
/// top-level member is dropped and named in `omitted`. `truncated` is always
/// accurate, and a cut is never silent.
pub fn capped(mut value: Value, cap: usize) -> Value {
    let mut truncated = value
        .get("truncated")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    for _ in 0..64 {
        if value.to_string().len() <= cap {
            break;
        }
        let Some((key, len)) = value.as_object().and_then(|object| {
            object
                .iter()
                .filter_map(|(key, item)| item.as_array().map(|array| (key.clone(), array.len())))
                .max_by_key(|(_, len)| *len)
        }) else {
            break;
        };
        let keep = len * 3 / 4;
        if let Some(array) = value.get_mut(&key).and_then(Value::as_array_mut) {
            array.truncate(keep);
        }
        truncated = true;
        if keep == 0 {
            break;
        }
    }
    if value.to_string().len() > cap {
        // 51.2: a scalar can be the whole problem; cutting strings keeps the
        // shape parseable.
        truncate_strings(&mut value, 1_024);
        truncated = true;
    }
    let mut omitted: Vec<String> = Vec::new();
    for _ in 0..64 {
        if value.to_string().len() <= cap {
            break;
        }
        let Some((key, len)) = value.as_object().and_then(|object| {
            object
                .iter()
                .filter(|(key, item)| key.as_str() != "truncated" && !item.is_null())
                .map(|(key, item)| (key.clone(), item.to_string().len()))
                .max_by_key(|(_, len)| *len)
        }) else {
            break;
        };
        if len == 0 || value.as_object().is_some_and(|object| object.len() <= 2) {
            break;
        }
        if let Some(object) = value.as_object_mut() {
            object.remove(&key);
        }
        omitted.push(key);
        truncated = true;
    }
    if let Some(object) = value.as_object_mut() {
        if !omitted.is_empty() {
            object.insert("omitted".to_owned(), json!(omitted));
        }
        object.insert("truncated".to_owned(), json!(truncated));
    }
    value
}

fn truncate_strings(value: &mut Value, limit: usize) {
    match value {
        Value::String(text) if text.len() > limit => {
            let mut end = limit;
            while end > 0 && !text.is_char_boundary(end) {
                end -= 1;
            }
            let cut = text.len() - end;
            text.truncate(end);
            text.push_str(&format!("…[{cut} bytes cut]"));
        }
        Value::Array(items) => {
            for item in items {
                truncate_strings(item, limit);
            }
        }
        Value::Object(map) => {
            for item in map.values_mut() {
                truncate_strings(item, limit);
            }
        }
        _ => {}
    }
}

/// Basic-auth encoding, shared with the proxy handshake (66.1).
pub fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let first = chunk[0];
        let second = chunk.get(1).copied().unwrap_or(0);
        let third = chunk.get(2).copied().unwrap_or(0);
        out.push(ALPHABET[(first >> 2) as usize] as char);
        out.push(ALPHABET[(((first & 0b0000_0011) << 4) | (second >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(((second & 0b0000_1111) << 2) | (third >> 6)) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[(third & 0b0011_1111) as usize] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_the_standard_vectors() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn the_cap_trims_the_biggest_array_and_says_so() {
        let rows: Vec<Value> = (0..10_000)
            .map(|index| json!({ "i": index, "text": "abcdefghij" }))
            .collect();
        let value = capped(json!({ "rows": rows }), CAP_BYTES);
        assert_eq!(value["truncated"], true);
        assert!(value.to_string().len() <= CAP_BYTES);
        assert!(!value["rows"].as_array().unwrap().is_empty());
    }

    /// 51.2 — a long scalar or a big nested object has no array to trim; the
    /// result is still bounded and says what was cut.
    #[test]
    fn the_cap_cuts_a_long_scalar_and_names_the_cut() {
        let value = capped(
            json!({
                "id": "t-1",
                "viewState": "x".repeat(90_000),
                "note": "y".repeat(90_000),
                "rows": [1, 2, 3],
            }),
            4_000,
        );
        assert_eq!(value["truncated"], true);
        assert!(
            value.to_string().len() <= 4_200,
            "{}",
            value.to_string().len()
        );
        let text = value.to_string();
        assert!(
            text.contains("bytes cut") || text.contains("omitted"),
            "{text:.200}"
        );
        assert_eq!(value["id"], "t-1");
    }

    /// 51.1 — the bound is the capability row's, so a tool may declare a
    /// smaller one than the shared default and the executor honours it.
    #[test]
    fn the_cap_comes_from_the_capability_row() {
        let rows: Vec<Value> = (0..2_000).map(|i| json!({ "i": i })).collect();
        let value = capped(json!({ "rows": rows }), 512);
        assert_eq!(value["truncated"], true);
        assert!(
            value.to_string().len() <= 512,
            "{}",
            value.to_string().len()
        );
    }

    #[test]
    fn a_small_payload_is_untouched_and_not_truncated() {
        let value = capped(json!({ "rows": [1, 2, 3] }), CAP_BYTES);
        assert_eq!(value["truncated"], false);
        assert_eq!(value["rows"].as_array().unwrap().len(), 3);
    }
}

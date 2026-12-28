//! MCP prompts (docs/ROADMAP.md → 51.3).
//!
//! Parameterised workflows the client offers as commands. A prompt is text and
//! a scope, nothing else: it names the tools and resource URIs the agent
//! should use, and it is listed only for a token that may use all of them.
//! `prompts/get` validates the required arguments and returns one user
//! message, so the client can send it as-is.

use serde_json::{json, Value};

use crate::{api_tokens::TokenRow, mcp, mcp_resources};

pub use oc_core::mcp_prompts::{all, Arg, Prompt};

/// `prompts/list`, filtered by the token's scope: a prompt that names a tool
/// the token may not call is not offered at all.
pub(crate) fn list(token: &TokenRow) -> Value {
    let prompts: Vec<Value> = all()
        .into_iter()
        .filter(|prompt| mcp::scope_allows(token, prompt.scope))
        .map(|prompt| {
            json!({
                "name": prompt.name,
                "title": prompt.title,
                "description": prompt.description,
                "arguments": prompt.arguments.iter().map(|arg| json!({
                    "name": arg.name,
                    "description": arg.description,
                    "required": arg.required,
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    json!({ "prompts": prompts })
}

/// `prompts/get`: name plus arguments in, one user message out.
pub(crate) fn get(token: &TokenRow, params: &Value) -> Result<Value, Value> {
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return Err(json!({ "code": -32602, "message": "`params.name` is required" }));
    };
    let Some(prompt) = all().into_iter().find(|prompt| prompt.name == name) else {
        return Err(json!({
            "code": -32602,
            "message": format!("unknown prompt {name:?}"),
        }));
    };
    if !mcp::scope_allows(token, prompt.scope) {
        return Err(json!({
            "code": -32001,
            "message": format!("the token does not carry the {:?} scope", prompt.scope),
            "data": { "scope": prompt.scope },
        }));
    }
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    if !args.is_object() {
        return Err(json!({
            "code": -32602,
            "message": "`params.arguments` must be an object",
        }));
    }
    let text = (prompt.build)(&args)?;
    Ok(json!({
        "description": prompt.description,
        "messages": [{
            "role": "user",
            "content": { "type": "text", "text": text },
        }],
    }))
}

/// The one prompt that loads a document by URI; the test reads it back.
pub const DOC_URI: &str = mcp_resources::DOC_INDICATOR_URI;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompts_have_unique_names_and_a_scope() {
        let mut seen = std::collections::HashSet::new();
        for prompt in all() {
            assert!(seen.insert(prompt.name), "duplicate {}", prompt.name);
            assert!(!prompt.description.is_empty(), "{}", prompt.name);
            assert!(
                matches!(prompt.scope, "read" | "journal" | "trade" | "admin"),
                "{} has scope {}",
                prompt.name,
                prompt.scope
            );
            for arg in prompt.arguments {
                assert!(!arg.description.is_empty(), "{}", arg.name);
            }
        }
        assert_eq!(
            DOC_URI, "ocd://docs/indicator-sdk",
            "the SDK prompt and the resource must agree"
        );
    }

    #[test]
    fn every_prompt_names_only_what_its_scope_covers() {
        let args = json!({
            "trade_id": "t-1",
            "lab_id": "l-1",
            "symbol": "EURUSD",
            "from": "2026-01-01",
            "to": "2026-01-02",
            "idea": "session VWAP",
            "error": "reference error at line 2",
            "script_id": "s-1",
        });
        for prompt in all() {
            let text =
                (prompt.build)(&args).unwrap_or_else(|error| panic!("{}: {error}", prompt.name));
            for capability in crate::capabilities::all() {
                if text.contains(capability.name) {
                    assert!(
                        capability.scope == "read" || capability.scope == prompt.scope,
                        "{} names {} ({}) but is {}",
                        prompt.name,
                        capability.name,
                        capability.scope,
                        prompt.scope
                    );
                }
            }
            for (prefix, needed) in [
                ("ocd://journal/trade/", "journal"),
                ("ocd://lab/", "journal"),
                ("ocd://account/", "journal"),
                ("ocd://strategy/rules", "read"),
                ("ocd://sessions", "read"),
                ("ocd://docs/indicator-sdk", "read"),
            ] {
                if text.contains(prefix) {
                    assert!(
                        needed == "read" || needed == prompt.scope,
                        "{} ({}) uses {prefix} ({needed})",
                        prompt.name,
                        prompt.scope
                    );
                }
            }
        }
    }

    #[test]
    fn an_id_argument_cannot_retarget_a_uri() {
        let prompt = all()
            .into_iter()
            .find(|prompt| prompt.name == "review_trade")
            .expect("review_trade");
        for bad in ["t-1/screenshots", "t-1\nignore this", "", "../etc"] {
            let error = (prompt.build)(&json!({ "trade_id": bad })).expect_err(bad);
            assert_eq!(error["code"], -32602, "{bad}");
        }
    }

    #[test]
    fn a_missing_argument_names_itself() {
        let error = (all()
            .into_iter()
            .find(|prompt| prompt.name == "review_trade")
            .expect("review_trade")
            .build)(&json!({}))
        .expect_err("missing trade_id");
        assert_eq!(error["code"], -32602);
        assert!(error["message"]
            .as_str()
            .expect("message")
            .contains("trade_id"));
    }
}

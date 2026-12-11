//! MCP prompts (docs/ROADMAP.md → 51.3).
//!
//! Parameterised workflows the client offers as commands. A prompt is text and
//! a scope, nothing else: it names the tools and resource URIs the agent
//! should use, and it is listed only for a token that may use all of them.
//! `prompts/get` validates the required arguments and returns one user
//! message, so the client can send it as-is.

use serde_json::{json, Value};

use crate::{api_tokens::TokenRow, mcp, mcp_resources};

pub struct Arg {
    pub name: &'static str,
    pub description: &'static str,
    pub required: bool,
}

pub struct Prompt {
    pub name: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    /// The highest scope any tool or resource in the text needs.
    pub scope: &'static str,
    pub arguments: &'static [Arg],
    pub build: fn(&Value) -> Result<String, Value>,
}

/// Reject a newline or other control character: the argument is interpolated
/// into instructions and URIs, so it must stay one printable value.
fn clean(key: &str, value: &str) -> Result<(), Value> {
    if value.chars().any(char::is_control) {
        return Err(json!({
            "code": -32602,
            "message": format!("`arguments.{key}` contains a control character"),
        }));
    }
    Ok(())
}

fn required(args: &Value, key: &str) -> Result<String, Value> {
    let value = args.get(key).and_then(Value::as_str).unwrap_or("").trim();
    if value.is_empty() {
        return Err(json!({
            "code": -32602,
            "message": format!("`arguments.{key}` is required"),
        }));
    }
    clean(key, value)?;
    Ok(value.to_owned())
}

/// An id that also becomes part of a resource URI.
fn required_id(args: &Value, key: &str) -> Result<String, Value> {
    let value = required(args, key)?;
    if !crate::mcp_resources::valid_id(&value) {
        return Err(json!({
            "code": -32602,
            "message": format!("`arguments.{key}` is not an id"),
        }));
    }
    Ok(value)
}

fn optional(args: &Value, key: &str) -> String {
    args.get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned()
}

/// The six prompts, in a stable order.
pub fn all() -> Vec<Prompt> {
    vec![
        Prompt {
            name: "review_trade",
            title: "Review one trade",
            description: "A structured post-mortem of one journal trade against the owner's rules.",
            scope: "journal",
            arguments: &[Arg {
                name: "trade_id",
                description: "Journal trade id",
                required: true,
            }],
            build: |args| {
                let id = required_id(args, "trade_id")?;
                Ok(format!(
                    "Review journal trade {id}.\n\n\
                     1. Read ocd://journal/trade/{id} and ocd://journal/trade/{id}/screenshots.\n\
                     2. Read ocd://strategy/rules for the owner's rules.\n\
                     3. Compare entry, stop, target and size with those rules; say which rule \
                     was followed and which was broken.\n\
                     4. If you need the baseline, call journal_stats grouped by \"tag\" and \
                     \"session\"; do not fetch what the trade already answers.\n\n\
                     Answer with: setup quality, execution, risk, what to repeat, what to change. \
                     Quote prices from the trade, do not invent them."
                ))
            },
        },
        Prompt {
            name: "weekly_review",
            title: "Weekly review",
            description: "A week of trading: win rate, expectancy, worst habits, best setups.",
            scope: "journal",
            arguments: &[Arg {
                name: "account",
                description: "Account id; empty means every account",
                required: false,
            }],
            build: |args| {
                let account = optional(args, "account");
                let filter = if account.is_empty() {
                    "all accounts".to_owned()
                } else {
                    format!("account {account}")
                };
                Ok(format!(
                    "Write a weekly review over {filter}.\n\n\
                     1. Call journal_stats over the last 7 days, grouped by session and by tag; \
                     then grouped by weekday and hour.\n\
                     2. Call journal_search twice over the same week: result \"win\" limit 500 \
                     and result \"loss\" limit 500. It returns newest first; rank by net \
                     yourself, the tool does not sort by result.\n\
                     3. Read ocd://strategy/rules and judge the week against it, not against \
                     general advice.\n\n\
                     Report: net and expectancy, the best and worst session, the setups that \
                     worked, the habit that cost the most, and at most three changes for next \
                     week. Name the trades you relied on."
                ))
            },
        },
        Prompt {
            name: "session_stats",
            title: "Session statistics",
            description: "Compare one symbol's price range across sessions over a date range.",
            scope: "read",
            arguments: &[
                Arg {
                    name: "symbol",
                    description: "Archive symbol id, e.g. EURUSD",
                    required: true,
                },
                Arg {
                    name: "from",
                    description: "First local date, YYYY-MM-DD",
                    required: true,
                },
                Arg {
                    name: "to",
                    description: "End date, exclusive, YYYY-MM-DD",
                    required: true,
                },
            ],
            build: |args| {
                let symbol = required(args, "symbol")?;
                let from = required(args, "from")?;
                let to = required(args, "to")?;
                Ok(format!(
                    "Compare the sessions of {symbol} from {from} to {to}.\n\n\
                     1. Read ocd://sessions for the session ids and the timezone.\n\
                     2. Call stats_query once per session with symbols [\"{symbol}\"], from \
                     \"{from}\", to \"{to}\", metric \"range\", unit \"pips\", group_by \
                     \"session_hour\" and filters {{\"session\":\"<id from step 1>\"}}; \
                     group_by session_hour requires that session id, so do not invent one.\n\
                     3. Use the aggregates the tool returns as they are.\n\n\
                     Answer which session-hour has the widest range and which the tightest, \
                     with the numbers and the timezone. This is price statistics, not trade \
                     results."
                ))
            },
        },
        Prompt {
            name: "explain_loss_streak",
            title: "Explain a loss streak",
            description: "Find the owner's worst losing streak and what preceded each loss.",
            scope: "journal",
            arguments: &[],
            build: |_args| {
                Ok("Explain the owner's worst losing streak.\n\n\
                     1. Call journal_search newest first (limit 500). A row with no result is \
                     still open: skip it. Walk the closed rows until you find the longest \
                     consecutive run of \"loss\".\n\
                     2. Call journal_get on each trade in that run for its notes and screenshots.\n\
                     3. Read ocd://strategy/rules and ocd://sessions.\n\n\
                     Say when the streak started, what the setups and sessions had in common, \
                     whether position size grew, and what rule (if any) was broken. Do not call \
                     the result luck; name evidence."
                    .to_owned())
            },
        },
        Prompt {
            name: "build_indicator",
            title: "Build an indicator",
            description:
                "Turn an idea into an indicator plugin that fits this terminal's contract.",
            scope: "read",
            arguments: &[Arg {
                name: "idea",
                description: "The indicator idea, in plain words",
                required: true,
            }],
            build: |args| {
                let idea = required(args, "idea")?;
                Ok(format!(
                    "Build an indicator for this idea: {idea}\n\n\
                     1. Read ocd://docs/indicator-sdk: the plugin is data plus one pure \
                     `compute`, its id is persisted in chart templates, and its params are \
                     the settings contract.\n\
                     2. Answer with the plugin object (id, label, pane, color, params, compute) \
                     and the one line that appends it to INDICATOR_PLUGINS.\n\
                     3. Keep `compute` linear and free of I/O; points carry `time` in seconds, \
                     oldest first, and only bars with a value.\n\n\
                     Do not invent helpers the contract does not have; if the idea needs a \
                     chart primitive (boxes, tables), say so instead of forcing a series."
                ))
            },
        },
        Prompt {
            name: "lab_report",
            title: "Lab account report",
            description: "A paper lab account's result and what it says about the strategy.",
            scope: "journal",
            arguments: &[Arg {
                name: "lab_id",
                description: "Lab account id",
                required: true,
            }],
            build: |args| {
                let id = required_id(args, "lab_id")?;
                Ok(format!(
                    "Write the report for lab account {id}.\n\n\
                     1. Read ocd://lab/{id}/report and ocd://account/{id}/equity.\n\
                     2. Call lab_stats for the same id.\n\n\
                     Report: starting balance, net, profit factor, drawdown and the flat spots \
                     on the curve. Compare with the account's hypothesis, not with a benchmark. \
                     Say plainly whether the sample is large enough to conclude anything."
                ))
            },
        },
    ]
}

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

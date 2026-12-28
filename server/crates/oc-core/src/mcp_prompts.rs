//! MCP prompt definitions and argument builders (docs/ROADMAP.md -> 51.3, 67.5).

use serde_json::{json, Value};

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
        Prompt {
            name: "write_indicator",
            title: "Write an indicator",
            description: "Write, test and request an indicator script using the SDK playbook.",
            scope: "journal",
            arguments: &[
                Arg {
                    name: "idea",
                    description: "The indicator idea in plain words",
                    required: true,
                },
                Arg {
                    name: "symbol",
                    description: "Archive symbol for the test, default EURUSD",
                    required: false,
                },
            ],
            build: |args| {
                let idea = required(args, "idea")?;
                let symbol = optional(args, "symbol");
                let symbol = if symbol.is_empty() {
                    "EURUSD".to_owned()
                } else {
                    symbol
                };
                Ok(format!(
                    "Write an indicator script for this idea: {idea}.\n\n\
                     1. Call capabilities, then read ocd://docs/indicator-sdk; use only the \
                     documented SDK v1 functions and the script tools the token may call.\n\
                     2. Call script_test on {symbol} over a small archive range; fix compile \
                     or runtime errors before saving.\n\
                     3. Call script_save_draft for the new script (or a new draft version with \
                     the parent you read), never expect it to apply itself.\n\
                     4. Call script_apply with the draft version when asked; the owner confirms \
                     the diff in the terminal."
                ))
            },
        },
        Prompt {
            name: "fix_script",
            title: "Fix a script from its error",
            description: "Diagnose a script error with the tools and request a corrected version.",
            scope: "journal",
            arguments: &[
                Arg {
                    name: "error",
                    description: "The compiler or runtime error text",
                    required: true,
                },
                Arg {
                    name: "script_id",
                    description: "Existing script id, when the source is stored",
                    required: false,
                },
            ],
            build: |args| {
                let error = required(args, "error")?;
                let script_id = optional(args, "script_id");
                let target = if script_id.is_empty() {
                    "the script source".to_owned()
                } else {
                    format!("script {script_id}")
                };
                Ok(format!(
                    "Fix {target} from this error: {error}\n\n\
                     1. Read ocd://docs/indicator-sdk, especially Common errors and fixes.\n\
                     2. If the id is given, call script_get; otherwise use the source the \
                     caller supplied. Call script_check on the current source and script_test \
                     over archive candles with script_test.\n\
                     3. Save the smallest correction with script_save_draft naming the current \
                     parent version; keep the previous version untouched.\n\
                     4. Explain the cause in one sentence and ask for script_apply; never claim \
                     the chart runs the draft until the owner confirms."
                ))
            },
        },
        Prompt {
            name: "explain_script",
            title: "Explain a script",
            description: "Explain what a stored or pasted indicator script does.",
            scope: "read",
            arguments: &[
                Arg {
                    name: "script_id",
                    description: "Stored script id",
                    required: false,
                },
                Arg {
                    name: "source",
                    description: "Inline source when no id is given",
                    required: false,
                },
            ],
            build: |args| {
                let script_id = optional(args, "script_id");
                let source = optional(args, "source");
                let target = if !script_id.is_empty() {
                    format!("stored script {script_id} via script_get")
                } else if !source.is_empty() {
                    "the inline source".to_owned()
                } else {
                    return Err(json!({
                        "code": -32602,
                        "message": "give `arguments.script_id` or `arguments.source`",
                    }));
                };
                Ok(format!(
                    "Explain {target}.\n\n\
                     1. Read ocd://docs/indicator-sdk for the SDK v1 execution model.\n\
                     2. Inspect the source with script_get when an id was given; call \
                     script_check and a short script_test when you need to confirm behavior.\n\n\
                     Describe inputs, plots, alerts and drawings, the per-bar state, and any \
                     repainting or look-ahead risk. Quote the relevant lines; do not run or \
                     change anything that is not read-only."
                ))
            },
        },
        Prompt {
            name: "build_backtest",
            title: "Build a backtest",
            description: "Turn an idea into a recorded backtest job and read its report.",
            scope: "journal",
            arguments: &[
                Arg {
                    name: "idea",
                    description: "The strategy idea or configuration in plain words",
                    required: true,
                },
                Arg {
                    name: "symbol",
                    description: "Archive symbol, default EURUSD",
                    required: false,
                },
            ],
            build: |args| {
                let idea = required(args, "idea")?;
                let symbol = optional(args, "symbol");
                let symbol = if symbol.is_empty() {
                    "EURUSD".to_owned()
                } else {
                    symbol
                };
                Ok(format!(
                    "Build a backtest for this idea: {idea}.\n\n\
                     1. Call capabilities to see whether this token may run backtests and \
                     which accounts/limits are visible.\n\
                     2. Compose a backtest_run with symbol {symbol}, the strategy source and \
                     the config (steps, spec, account, costs, history if requested).\n\
                     3. Poll backtest_status until it finishes, then call backtest_report for \
                     the run id; use experiments_compare for a variant.\n\n\
                     Report the dataset/source, net, drawdown, trade count and the main \
                     weakness; never present a backtest as a live fill."
                ))
            },
        },
    ]
}

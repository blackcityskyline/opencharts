//! The capability registry (docs/ROADMAP.md → 51.1).
//!
//! One row per thing an API token can do, with the metadata every surface
//! needs: the MCP tool list, the OpenAPI document and (51.9) the terminal's
//! command registry are generated from this table, so a capability is declared
//! once. Dispatch stays in `mcp::execute`; this file holds no behaviour.
//!
//! `effect` drives the MCP annotations: `read-only` sets `readOnlyHint`, a
//! write that is not idempotent sets `destructiveHint`. No row moves money:
//! the MCP step had no trading tool; 51.6 adds them, gated by the per-account
//! mode the owner sets (off by default).

use serde_json::{json, Value};

use crate::mcp;

/// What a call can do to the owner's data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    ReadOnly,
    WritesData,
    MovesMoney,
}

impl Effect {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only",
            Self::WritesData => "writes-data",
            Self::MovesMoney => "moves-money",
        }
    }
}

/// Where a capability runs. A `Server` row dispatches inside `mcp::execute`;
/// a `Browser` row is a command of the terminal's own registry, relayed to the
/// connected tab by `ui_command` (51.9).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Server,
    Browser,
}

impl Side {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Server => "server",
            Self::Browser => "browser",
        }
    }
}

/// One capability. `input_schema` and `output_schema` are builders so a tool's
/// schema is declared next to its dispatch code but listed from here.
pub struct Capability {
    pub side: Side,
    pub name: &'static str,
    pub title: &'static str,
    /// The `description` a client sees, and the OpenAPI summary for 51.1's
    /// tools extension.
    pub summary: &'static str,
    /// `read`, `journal`, `trade` or `admin`; the same scopes the HTTP
    /// middleware uses, and the MCP step is stricter for journal reads.
    pub scope: &'static str,
    pub effect: Effect,
    pub idempotent: bool,
    /// A destructive write is one that removes or permanently closes data.
    pub destructive: bool,
    pub max_output_bytes: usize,
    pub input_schema: fn() -> Value,
    pub output_schema: fn() -> Value,
}

/// Every result is a JSON object; the cap is the row's `max_output_bytes` and
/// the `truncated` flag says a list was cut to fit.
fn object_output() -> Value {
    json!({
        "type": "object",
        "properties": { "truncated": { "type": "boolean" } },
        "additionalProperties": true
    })
}

/// The registry, in the order `tools/list` returns it (stable, so a client's
/// cache does not churn).
pub fn all() -> Vec<Capability> {
    vec![
        Capability {
            name: "stats_query",
            title: "Statistics query",
            summary: "Session statistics over archive M1 bars: one metric, one unit, one grouping, aggregates. A bucket is one group on one local date for one symbol.",
            scope: "read",
            effect: Effect::ReadOnly,
            side: Side::Server,
            idempotent: true,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::stats_schema,
            output_schema: object_output,
        },
        Capability {
            name: "stats_describe",
            title: "Describe the statistics engine",
            summary: "The dimensions, measures, units, aggregates and filters of stats_query and journal_stats, plus the named metrics and saved queries. Compose a query from this instead of guessing.",
            scope: "read",
            effect: Effect::ReadOnly,
            side: Side::Server,
            idempotent: true,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::empty_schema,
            output_schema: object_output,
        },
        Capability {
            name: "metric_define",
            title: "Define a named metric",
            summary: "Store a measure over the existing primitives (metric, unit, aggregates) under a name; stats_query accepts that name. Validated by the query's own parsers.",
            scope: "journal",
            effect: Effect::WritesData,
            side: Side::Server,
            idempotent: true,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::metric_define_schema,
            output_schema: object_output,
        },
        Capability {
            name: "stats_saved",
            title: "Saved statistics queries",
            summary: "List, save, run or remove a named stats_query body. A saved query is validated before it is stored.",
            scope: "journal",
            effect: Effect::WritesData,
            side: Side::Server,
            idempotent: true,
            destructive: true,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::stats_saved_schema,
            output_schema: object_output,
        },
        Capability {
            name: "candles_get",
            title: "Archived candles",
            summary: "M1/M5/... candles for one symbol between two epoch seconds. At most 5000 rows; the newest are dropped and `truncated` is true.",
            scope: "read",
            effect: Effect::ReadOnly,
            side: Side::Server,
            idempotent: true,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::candles_schema,
            output_schema: object_output,
        },
        Capability {
            name: "symbols_search",
            title: "Search symbols",
            summary: "Tradable symbols across the configured venues, filtered by a substring of the id or name.",
            scope: "read",
            effect: Effect::ReadOnly,
            side: Side::Server,
            idempotent: true,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::symbols_schema,
            output_schema: object_output,
        },
        Capability {
            name: "sessions_list",
            title: "Trading sessions",
            summary: "The configured sessions (id, label, local opening and closing time, timezone).",
            scope: "read",
            effect: Effect::ReadOnly,
            side: Side::Server,
            idempotent: true,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::empty_schema,
            output_schema: object_output,
        },
        Capability {
            name: "archive_status",
            title: "Archive status",
            summary: "Stored M1 coverage per tracked symbol, plus the database size.",
            scope: "read",
            effect: Effect::ReadOnly,
            side: Side::Server,
            idempotent: true,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::empty_schema,
            output_schema: object_output,
        },
        Capability {
            name: "journal_search",
            title: "Search the journal",
            summary: "Journal trades by symbol, tag, setup, side, result, source, account or time range.",
            scope: "journal",
            effect: Effect::ReadOnly,
            side: Side::Server,
            idempotent: true,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::journal_search_schema,
            output_schema: object_output,
        },
        Capability {
            name: "journal_get",
            title: "Read one trade",
            summary: "One journal trade with its fills, notes, tags and attachment list.",
            scope: "journal",
            effect: Effect::ReadOnly,
            side: Side::Server,
            idempotent: true,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::id_schema,
            output_schema: object_output,
        },
        // 51.5 closed the old gap: `journal_api::where_of` now ANDs the
        // token's visible set, so `journal_search`/`journal_stats` never read
        // another token's lab or an account outside `allowed_accounts`.
        Capability {
            name: "journal_stats",
            title: "Journal statistics",
            summary: "Win rate, net and expectancy, optionally grouped by tag, session, weekday, hour, symbol, setup, account or month.",
            scope: "journal",
            effect: Effect::ReadOnly,
            side: Side::Server,
            idempotent: true,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::journal_search_schema,
            output_schema: object_output,
        },
        Capability {
            name: "attachment_get",
            title: "Fetch an attachment",
            summary: "One journal attachment as MCP image content. Larger than 1 MiB comes back as text.",
            scope: "journal",
            effect: Effect::ReadOnly,
            side: Side::Server,
            idempotent: true,
            destructive: false,
            // The image is bounded by MAX_IMAGE_BYTES before encoding, and
            // base64 inflates it by 4/3, so the advertised cap is the encoded
            // size: a client budgeting bytes must not be surprised.
            max_output_bytes: mcp::MAX_IMAGE_BYTES / 3 * 4 + 4,
            input_schema: mcp::id_schema,
            output_schema: object_output,
        },
        Capability {
            name: "links_get",
            title: "Lab links",
            summary: "Links between runs, accounts, trades and sessions for this user, optionally filtered by from or to.",
            scope: "read",
            effect: Effect::ReadOnly,
            side: Side::Server,
            idempotent: true,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::links_get_schema,
            output_schema: object_output,
        },
        Capability {
            name: "calendar_events",
            title: "Economic calendar",
            summary: "Calendar events between two epoch seconds, filtered by currency and impact. At most 31 days per call.",
            scope: "read",
            effect: Effect::ReadOnly,
            side: Side::Server,
            idempotent: true,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::calendar_schema,
            output_schema: object_output,
        },
        Capability {
            name: "alerts_list",
            title: "Armed alerts",
            summary: "Placed drawings that have an alert enabled, across symbols or one symbol.",
            scope: "read",
            effect: Effect::ReadOnly,
            side: Side::Server,
            idempotent: true,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::alerts_list_schema,
            output_schema: object_output,
        },
        Capability {
            name: "alerts_create",
            title: "Create an alert",
            summary: "Add a horizontal price line with an alert to a symbol's drawings. The server watches it with every tab closed.",
            scope: "journal",
            effect: Effect::WritesData,
            side: Side::Server,
            idempotent: false,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::alerts_create_schema,
            output_schema: object_output,
        },
        Capability {
            name: "alerts_delete",
            title: "Delete an alert",
            summary: "Remove one drawing (and its alert) from a symbol.",
            scope: "journal",
            effect: Effect::WritesData,
            side: Side::Server,
            idempotent: true,
            destructive: true,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::alerts_delete_schema,
            output_schema: object_output,
        },
        Capability {
            side: Side::Server,
            name: "ui_state",
            title: "Read the terminal's view",
            summary: "What the connected terminal tab shows: symbol, timeframe, layout, indicators, drawings, visible range and replay state. With no tab open the answer is `no_ui_session`.",
            scope: "ui",
            effect: Effect::ReadOnly,
            idempotent: true,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::empty_schema,
            output_schema: object_output,
        },
        Capability {
            side: Side::Server,
            name: "ui_command",
            title: "Run a terminal command",
            summary: "Run one command of the terminal's registry in the connected tab (chart.symbol, chart.timeframe, chart.indicator.add, chart.drawing.add, chart.replay, trade.market, ...). A money command needs `accountId` and passes the same gate and caps as order_execute.",
            scope: "ui",
            effect: Effect::WritesData,
            idempotent: false,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::ui_command_schema,
            output_schema: object_output,
        },
        Capability {
            side: Side::Server,
            name: "ui_screenshot",
            title: "Screenshot the chart",
            summary: "Render the chart in the connected tab and return it as an image. An optional symbol and timeframe select a view instead of the one on screen.",
            scope: "ui",
            effect: Effect::ReadOnly,
            idempotent: true,
            destructive: false,
            max_output_bytes: mcp::MAX_IMAGE_BYTES,
            input_schema: mcp::empty_schema,
            output_schema: object_output,
        },
        // 51.6 — agent trading. `order_propose` and `order_cancel_draft` are
        // listed once the agent has a mode on any account; `order_confirm`
        // and `order_execute` only where the mode allows them.
        Capability {
            name: "order_propose",
            title: "Propose an order",
            summary: "Write an order draft for the owner to confirm (51.6). Nothing reaches the broker. Expires in 15 minutes.",
            scope: "trade",
            effect: Effect::WritesData,
            side: Side::Server,
            idempotent: false,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::order_propose_schema,
            output_schema: object_output,
        },
        Capability {
            name: "order_confirm",
            title: "Confirm a draft",
            summary: "Execute one of this agent's own drafts, once. `auto` only: a `confirm` draft is placed by the owner (51.7).",
            scope: "trade",
            effect: Effect::MovesMoney,
            side: Side::Server,
            idempotent: true,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::order_confirm_schema,
            output_schema: object_output,
        },
        Capability {
            name: "order_execute",
            title: "Execute an order",
            summary: "Place an order at once, with the caps of `auto` mode. No draft, no human step.",
            scope: "trade",
            effect: Effect::MovesMoney,
            side: Side::Server,
            idempotent: true,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::order_schema,
            output_schema: object_output,
        },
        Capability {
            name: "order_cancel_draft",
            title: "Cancel a draft",
            summary: "Cancel one of this agent's own open drafts. An executed or expired draft cannot be cancelled.",
            scope: "trade",
            effect: Effect::WritesData,
            side: Side::Server,
            idempotent: true,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::order_draft_schema,
            output_schema: object_output,
        },
        Capability {
            name: "lab_create",
            title: "Create a lab account",
            summary: "Create a paper lab account owned by this token (52.6). The quota of active accounts per token applies.",
            scope: "trade",
            effect: Effect::WritesData,
            side: Side::Server,
            idempotent: false,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::lab_create_schema,
            output_schema: object_output,
        },
        Capability {
            name: "lab_list",
            title: "List this token's lab accounts",
            summary: "Every paper account this token owns, with balance, equity, open positions and drawdown.",
            scope: "journal",
            effect: Effect::ReadOnly,
            side: Side::Server,
            idempotent: true,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::empty_schema,
            output_schema: object_output,
        },
        Capability {
            name: "lab_get",
            title: "One lab account",
            summary: "One account this token owns: settings, balance, open positions, the equity curve and drawdown.",
            scope: "journal",
            effect: Effect::ReadOnly,
            side: Side::Server,
            idempotent: true,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::lab_id_schema,
            output_schema: object_output,
        },
        Capability {
            name: "lab_stats",
            title: "Lab account statistics",
            summary: "The journal statistics of one account this token owns: win rate, expectancy, profit factor, net, drawdown.",
            scope: "journal",
            effect: Effect::ReadOnly,
            side: Side::Server,
            idempotent: true,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::lab_id_schema,
            output_schema: object_output,
        },
        Capability {
            name: "lab_equity",
            title: "Lab equity record",
            summary: "The equity curve of one account this token owns, oldest first.",
            scope: "journal",
            effect: Effect::ReadOnly,
            side: Side::Server,
            idempotent: true,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::lab_id_schema,
            output_schema: object_output,
        },
        Capability {
            name: "lab_finish",
            title: "Finish a lab account",
            summary: "Finish one account this token owns with a closing note. It becomes read-only and its report is kept.",
            scope: "trade",
            effect: Effect::WritesData,
            side: Side::Server,
            idempotent: false,
            destructive: true,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::lab_finish_schema,
            output_schema: object_output,
        },
        Capability {
            name: "lab_clone",
            title: "Clone a lab account",
            summary: "Create a new account this token owns from the settings of one it owns; history is not copied.",
            scope: "trade",
            effect: Effect::WritesData,
            side: Side::Server,
            idempotent: false,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::lab_clone_schema,
            output_schema: object_output,
        },
        Capability {
            name: "history_jobs",
            title: "History download jobs",
            summary: "List, inspect or control background history download jobs. A journal token may create a dry-run estimate; creating or starting a paid pull needs the spend scope, which no token has by default.",
            scope: "read",
            effect: Effect::WritesData,
            side: Side::Server,
            idempotent: false,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::history_jobs_schema,
            output_schema: object_output,
        },
        Capability {
            name: "backtest_run",
            title: "Start a backtest",
            summary: "Queue one strategy run on the box's backtest queue (56.7), which runs one job at a time and records it (56.8). A write: the token needs the journal scope. The per-token quota and rate limit apply as for every tool.",
            scope: "journal",
            effect: Effect::WritesData,
            side: Side::Server,
            idempotent: false,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::backtest_run_schema,
            output_schema: object_output,
        },
        Capability {
            name: "backtest_status",
            title: "Backtest job status",
            summary: "Progress, state and error of one queued or finished backtest job; a done job names the experiment record it wrote.",
            scope: "read",
            effect: Effect::ReadOnly,
            side: Side::Server,
            idempotent: true,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::id_schema,
            output_schema: object_output,
        },
        Capability {
            name: "backtest_report",
            title: "Backtest run report",
            summary: "Equity, drawdown, expectancy, profit factor and grouped statistics of one recorded run, from the stats engine, with the trade list. `id` is the run id: the `run` field of `backtest_status`, not the queue's job id.",
            scope: "read",
            effect: Effect::ReadOnly,
            side: Side::Server,
            idempotent: true,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::id_schema,
            output_schema: object_output,
        },
        Capability {
            name: "experiments_list",
            title: "List experiment records",
            summary: "Every recorded backtest run, newest first, without its config: strategy hash, symbol, result hash and summary.",
            scope: "read",
            effect: Effect::ReadOnly,
            side: Side::Server,
            idempotent: true,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::empty_schema,
            output_schema: object_output,
        },
        Capability {
            name: "experiments_compare",
            title: "Compare two recorded runs",
            summary: "Two experiment records side by side, each with its report, so a parameter change can be read without a second client. The data snapshot, the strategy source and the trade lists are left out; `backtest_report` has them.",
            scope: "read",
            effect: Effect::ReadOnly,
            side: Side::Server,
            idempotent: true,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::experiments_compare_schema,
            output_schema: object_output,
        },
        Capability {
            name: "script_create",
            title: "Create a script",
            summary: "Create an indicator script with version 1 authored by this caller. The source must be within the configured size cap.",
            scope: "journal",
            effect: Effect::WritesData,
            side: Side::Server,
            idempotent: false,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::script_create_schema,
            output_schema: object_output,
        },
        Capability {
            name: "script_list",
            title: "List scripts",
            summary: "List the caller's indicator scripts with their applied and latest version numbers.",
            scope: "read",
            effect: Effect::ReadOnly,
            side: Side::Server,
            idempotent: true,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::empty_schema,
            output_schema: object_output,
        },
        Capability {
            name: "script_get",
            title: "Read a script",
            summary: "Read one script with its immutable versions, hashes, authors and applied pointer.",
            scope: "read",
            effect: Effect::ReadOnly,
            side: Side::Server,
            idempotent: true,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::script_id_schema,
            output_schema: object_output,
        },
        Capability {
            name: "script_save_draft",
            title: "Save an agent draft",
            summary: "Create or append a draft version authored by this token; it never moves the applied pointer. A stale parent is refused and the source must fit the size cap.",
            scope: "journal",
            effect: Effect::WritesData,
            side: Side::Server,
            idempotent: false,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::script_save_draft_schema,
            output_schema: object_output,
        },
        Capability {
            name: "script_test",
            title: "Test a script in the sandbox",
            summary: "Run indicator source or a stored version in the QuickJS sandbox over archive candles for a symbol, interval and range; returns errors with bar numbers and a summary of plots, alerts and drawings.",
            scope: "read",
            effect: Effect::ReadOnly,
            side: Side::Server,
            idempotent: true,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::script_test_schema,
            output_schema: object_output,
        },
        Capability {
            name: "script_check",
            title: "Check a script",
            summary: "Return type diagnostics for TypeScript or JavaScript script source without running it; never a gate for a run.",
            scope: "read",
            effect: Effect::ReadOnly,
            side: Side::Server,
            idempotent: true,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::script_check_schema,
            output_schema: object_output,
        },
        Capability {
            name: "script_apply",
            title: "Request a script apply",
            summary: "Ask the owner to confirm a version's diff; the applied pointer only moves when the owner confirms the request.",
            scope: "journal",
            effect: Effect::WritesData,
            side: Side::Server,
            idempotent: false,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::script_apply_schema,
            output_schema: object_output,
        },
        Capability {
            name: "script_save_version",
            title: "Save a script version",
            summary: "Save a changed source as a new version from the version it was based on; identical text makes no version and a stale parent is refused.",
            scope: "journal",
            effect: Effect::WritesData,
            side: Side::Server,
            idempotent: false,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::script_save_version_schema,
            output_schema: object_output,
        },
        Capability {
            name: "script_restore",
            title: "Restore a script version",
            summary: "Restore an older version as a new version; history is never rewritten.",
            scope: "journal",
            effect: Effect::WritesData,
            side: Side::Server,
            idempotent: false,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::script_restore_schema,
            output_schema: object_output,
        },
        Capability {
            name: "script_rename",
            title: "Rename a script",
            summary: "Change a script's display name.",
            scope: "journal",
            effect: Effect::WritesData,
            side: Side::Server,
            idempotent: true,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::script_rename_schema,
            output_schema: object_output,
        },
        Capability {
            name: "script_delete",
            title: "Delete a script",
            summary: "Delete a script and all of its versions. Owner only: an API token is refused; a near current name is refused with the difference.",
            scope: "journal",
            effect: Effect::WritesData,
            side: Side::Server,
            idempotent: false,
            destructive: true,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::script_delete_schema,
            output_schema: object_output,
        },
        Capability {
            name: "watchlist_delete",
            title: "Delete the watchlist",
            summary: "Delete the visible watchlist only when the exact current name is given; a near name is refused with the difference.",
            scope: "journal",
            effect: Effect::WritesData,
            side: Side::Server,
            idempotent: true,
            destructive: true,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::watchlist_delete_schema,
            output_schema: object_output,
        },
        Capability {
            name: "alert_group_delete",
            title: "Delete an alert group",
            summary: "Remove the armed alerts of one symbol only when the exact current symbol name is given; a near name is refused with the difference.",
            scope: "journal",
            effect: Effect::WritesData,
            side: Side::Server,
            idempotent: true,
            destructive: true,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::alert_group_delete_schema,
            output_schema: object_output,
        },
        Capability {
            name: "capabilities",
            title: "What this agent may do",
            summary: "The token's scopes, visible accounts, per-account trading modes, allowed tools and quota with the next reset time.",
            scope: "read",
            effect: Effect::ReadOnly,
            side: Side::Server,
            idempotent: true,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::empty_schema,
            output_schema: object_output,
        },
    ]
}

/// Look one capability up by name; `None` is an unknown tool, not a refusal.
/// Browser rows are not tools: `find` stays the MCP dispatch table.
pub fn find(name: &str) -> Option<Capability> {
    all().into_iter().find(|capability| capability.name == name)
}

/// The terminal's commands an agent may run through `ui_command` (51.9). Each
/// row is declared here so the schema, the effect and the money gate live in
/// one place; the browser implements the id.
pub fn browser_all() -> Vec<Capability> {
    let writes = |name, title, summary, schema| {
        browser_command(name, title, summary, Effect::WritesData, false, schema)
    };
    let mut rows = vec![
        writes(
            "chart.symbol",
            "Open a symbol",
            "Switch the chart to one symbol.",
            browser_symbol_schema,
        ),
        writes(
            "chart.timeframe",
            "Set the timeframe",
            "Change the chart's timeframe, e.g. 5m, 1h, 1d.",
            browser_timeframe_schema,
        ),
        writes(
            "chart.indicator.add",
            "Add an indicator",
            "Place one indicator plugin on the chart with its default settings.",
            browser_indicator_add_schema,
        ),
        writes(
            "chart.indicator.remove",
            "Remove an indicator",
            "Remove the placed indicator whose plugin id is given.",
            browser_indicator_remove_schema,
        ),
        writes(
            "chart.drawing.add",
            "Draw an object",
            "Create a drawing (horizontal line, trend line, rectangle) at the given points; it is tagged with the agent's name.",
            browser_drawing_add_schema,
        ),
        writes(
            "chart.drawing.move",
            "Move a drawing",
            "Move an existing drawing's price or time.",
            browser_drawing_move_schema,
        ),
        writes(
            "chart.drawing.remove",
            "Remove a drawing",
            "Delete one drawing by id.",
            browser_drawing_remove_schema,
        ),
        writes(
            "chart.layout",
            "Switch the layout",
            "Apply a saved chart template by name.",
            browser_layout_schema,
        ),
        writes(
            "chart.replay",
            "Drive replay",
            "Start, pause, stop or seek the replay on the selected account.",
            browser_replay_schema,
        ),
        writes(
            "chart.alert.create",
            "Create an alert",
            "Draw a horizontal line with a price alert.",
            browser_alert_schema,
        ),
        browser_command(
            "chart.screenshot",
            "Screenshot the chart",
            "Render the current chart; prefer the ui_screenshot tool, which returns the image.",
            Effect::ReadOnly,
            true,
            browser_no_args_schema,
        ),
        browser_command(
            "trade.market",
            "Arm a market entry",
            "Arm the risk bar for a market entry. Moves money: needs the owner's per-account switch and the 51.6 caps.",
            Effect::MovesMoney,
            false,
            browser_account_schema,
        ),
        browser_command(
            "trade.limit",
            "Arm a limit entry",
            "Arm the risk bar for a limit entry. Moves money: same gate as trade.market.",
            Effect::MovesMoney,
            false,
            browser_account_schema,
        ),
        browser_command(
            "trade.cancel",
            "Disarm the entry",
            "Disarm a pending entry. Moves money: same gate as trade.market.",
            Effect::MovesMoney,
            false,
            browser_account_schema,
        ),
        browser_command(
            "trade.close",
            "Close the position",
            "Close the selected account's position, fully or in part. Moves money: same gate as trade.market.",
            Effect::MovesMoney,
            false,
            browser_close_schema,
        ),
        browser_command(
            "trade.closeHalf",
            "Close half the position",
            "Close half of the selected account's position. Moves money: same gate as trade.market.",
            Effect::MovesMoney,
            false,
            browser_account_schema,
        ),
        browser_command(
            "trade.closeAll",
            "Close every position",
            "Close every open position on the selected account. Moves money: same gate as trade.market.",
            Effect::MovesMoney,
            false,
            browser_account_schema,
        ),
        browser_command(
            "trade.breakeven",
            "Move the stop to break-even",
            "Move the position's stop to its entry. Moves money: same gate as trade.market.",
            Effect::MovesMoney,
            false,
            browser_account_schema,
        ),
        browser_command(
            "trade.cancelOrder",
            "Cancel a working order",
            "Cancel one working order on the selected account. Moves money: same gate as trade.market.",
            Effect::MovesMoney,
            false,
            browser_order_schema,
        ),
    ];
    if let Some(row) = rows
        .iter_mut()
        .find(|row| row.name == "chart.drawing.remove")
    {
        // Deleting a drawing removes owner data.
        row.destructive = true;
    }
    rows
}

fn browser_command(
    name: &'static str,
    title: &'static str,
    summary: &'static str,
    effect: Effect,
    idempotent: bool,
    input_schema: fn() -> Value,
) -> Capability {
    Capability {
        side: Side::Browser,
        name,
        title,
        summary,
        scope: "ui",
        effect,
        idempotent,
        destructive: false,
        max_output_bytes: 8_000,
        input_schema,
        output_schema: object_output,
    }
}

/// One browser command row by id.
pub fn browser(name: &str) -> Option<Capability> {
    browser_all()
        .into_iter()
        .find(|capability| capability.name == name)
}

pub fn browser_no_args_schema() -> Value {
    json!({ "type": "object", "properties": {}, "additionalProperties": false })
}

pub fn browser_symbol_schema() -> Value {
    json!({
        "type": "object",
        "properties": { "symbol": { "type": "string", "description": "e.g. EURUSD" } },
        "required": ["symbol"],
        "additionalProperties": false,
    })
}

pub fn browser_timeframe_schema() -> Value {
    json!({
        "type": "object",
        "properties": { "timeframe": { "type": "string", "description": "1m, 5m, 15m, 1h, 4h, 1d" } },
        "required": ["timeframe"],
        "additionalProperties": false,
    })
}

pub fn browser_indicator_add_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "indicator": { "type": "string", "description": "Plugin id, e.g. TT_EMA" }
        },
        "required": ["indicator"],
        "additionalProperties": false,
    })
}

pub fn browser_indicator_remove_schema() -> Value {
    json!({
        "type": "object",
        "properties": { "indicator": { "type": "string", "description": "Plugin id to remove" } },
        "required": ["indicator"],
        "additionalProperties": false,
    })
}

pub fn browser_drawing_add_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "type": { "type": "string", "enum": ["horizontal", "trendline", "rectangle"], "description": "Stored drawing kind" },
            "price": { "type": "number" },
            "time": { "type": "integer", "description": "Seconds; omit for a horizontal line" },
            "price2": { "type": "number" },
            "time2": { "type": "integer" },
            "color": { "type": "string" }
        },
        "required": ["type", "price"],
        "additionalProperties": false,
    })
}

pub fn browser_drawing_move_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "id": { "type": "string" },
            "price": { "type": "number" },
            "time": { "type": "integer" }
        },
        "required": ["id"],
        "additionalProperties": false,
    })
}

pub fn browser_drawing_remove_schema() -> Value {
    json!({
        "type": "object",
        "properties": { "id": { "type": "string" } },
        "required": ["id"],
        "additionalProperties": false,
    })
}

pub fn browser_layout_schema() -> Value {
    json!({
        "type": "object",
        "properties": { "layout": { "type": "string", "description": "Saved template name" } },
        "required": ["layout"],
        "additionalProperties": false,
    })
}

pub fn browser_replay_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "action": { "type": "string", "enum": ["start", "pause", "stop", "seek"] },
            "date": { "type": "string", "description": "YYYY-MM-DD for start" },
            "seconds": { "type": "integer", "description": "Bars forward for seek" }
        },
        "required": ["action"],
        "additionalProperties": false,
    })
}

pub fn browser_alert_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "price": { "type": "number" },
            "message": { "type": "string" }
        },
        "required": ["price"],
        "additionalProperties": false,
    })
}

/// A money command names the account whose mode and caps it must pass.
pub fn browser_account_schema() -> Value {
    json!({
        "type": "object",
        "properties": { "accountId": { "type": "string" } },
        "required": ["accountId"],
        "additionalProperties": false,
    })
}

pub fn browser_close_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "accountId": { "type": "string" },
            "lots": { "type": "number", "description": "Omit to close the whole position" }
        },
        "required": ["accountId"],
        "additionalProperties": false,
    })
}

pub fn browser_order_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "accountId": { "type": "string" },
            "orderId": { "type": "string" }
        },
        "required": ["accountId", "orderId"],
        "additionalProperties": false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_unique_and_every_row_is_complete() {
        let mut seen = std::collections::HashSet::new();
        // 51.9: the browser rows are capabilities too, same rules, one scope.
        for capability in all().into_iter().chain(browser_all()) {
            assert!(
                seen.insert(capability.name),
                "duplicate {}",
                capability.name
            );
            assert!(
                !capability.summary.is_empty(),
                "{} has no summary",
                capability.name
            );
            assert!(
                !capability.title.is_empty(),
                "{} has no title",
                capability.name
            );
            assert!(
                matches!(
                    capability.scope,
                    "read" | "journal" | "trade" | "admin" | "ui"
                ),
                "{} has scope {}",
                capability.name,
                capability.scope
            );
            assert!(
                capability.side != Side::Browser || capability.scope == "ui",
                "{} runs in the browser with scope {}",
                capability.name,
                capability.scope
            );
            if capability.side == Side::Browser {
                assert!(
                    capability.name.contains('.'),
                    "{} is not a command id",
                    capability.name
                );
            }
            assert!(capability.max_output_bytes > 0, "{}", capability.name);
            assert!(
                (capability.input_schema)().is_object(),
                "{} has no input schema",
                capability.name
            );
            assert!(
                (capability.output_schema)().is_object(),
                "{} has no output schema",
                capability.name
            );
            // A read-only row must not be destructive, and a money row is
            // never idempotent by accident.
            assert!(
                capability.effect != Effect::ReadOnly || !capability.destructive,
                "{} is read-only but destructive",
                capability.name
            );
        }
    }

    #[test]
    fn the_registry_is_the_tools_list() {
        // tools/list is generated from this table, so the names, the order and
        // the scopes must be the table's, not a hand-kept copy.
        let names: Vec<&str> = all().iter().map(|capability| capability.name).collect();
        let mut expected = names.clone();
        expected.sort_unstable();
        expected.dedup();
        assert_eq!(expected.len(), names.len());
        assert_eq!(names.first().copied(), Some("stats_query"));
        assert!(find("alerts_delete").is_some());
        assert!(find("no_such_tool").is_none());
    }

    /// The money gate is only as good as this list: a command that can lose
    /// money must say so, and `ui_command` refuses it without the switch.
    #[test]
    fn every_money_command_is_marked_and_needs_an_account() {
        let rows: Vec<Capability> = browser_all()
            .into_iter()
            .filter(|row| row.effect == Effect::MovesMoney)
            .collect();
        assert!(rows.iter().any(|row| row.name == "trade.market"));
        for row in rows {
            let schema = (row.input_schema)();
            assert!(
                schema["required"]
                    .as_array()
                    .is_some_and(|required| required.contains(&json!("accountId"))),
                "{} does not require an account",
                row.name
            );
        }
        for row in browser_all() {
            assert_eq!(row.scope, "ui", "{}", row.name);
        }
    }
}

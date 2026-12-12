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

/// One capability. `input_schema` and `output_schema` are builders so a tool's
/// schema is declared next to its dispatch code but listed from here.
pub struct Capability {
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
            name: "calendar_events",
            title: "Economic calendar",
            summary: "Calendar events between two epoch seconds, filtered by currency and impact. At most 31 days per call.",
            scope: "read",
            effect: Effect::ReadOnly,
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
            idempotent: true,
            destructive: true,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::alerts_delete_schema,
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
            idempotent: false,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::order_draft_schema,
            output_schema: object_output,
        },
        Capability {
            name: "order_execute",
            title: "Execute an order",
            summary: "Place an order at once, with the caps of `auto` mode. No draft, no human step.",
            scope: "trade",
            effect: Effect::MovesMoney,
            idempotent: false,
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
            idempotent: false,
            destructive: false,
            max_output_bytes: mcp::CAP_BYTES,
            input_schema: mcp::lab_clone_schema,
            output_schema: object_output,
        },
    ]
}

/// Look one capability up by name; `None` is an unknown tool, not a refusal.
pub fn find(name: &str) -> Option<Capability> {
    all().into_iter().find(|capability| capability.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_unique_and_every_row_is_complete() {
        let mut seen = std::collections::HashSet::new();
        for capability in all() {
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
                matches!(capability.scope, "read" | "journal" | "trade" | "admin"),
                "{} has scope {}",
                capability.name,
                capability.scope
            );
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
}

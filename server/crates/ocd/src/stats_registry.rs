//! Self-describing statistics and owner-defined measures
//! (docs/ROADMAP.md → 51.4).
//!
//! `stats_describe` answers what the engine understands, so an agent composes a
//! query instead of guessing. A named metric is **data**, not code: a measure
//! over the existing primitives (`metric` + `unit` + `aggregates`), validated
//! by the same parsers a query uses, and expanded by `stats::spec_of`. A saved
//! query is a whole `stats_query` body, validated with the same function.
//!
//! New code is only needed when a new primitive appears (a measure over raw
//! data); that stays one function in `oc_core::stats`.

use axum::http::StatusCode;
use serde_json::{json, Value};
use sqlx::SqlitePool;

use crate::{
    auth::ApiError,
    stats::{self, QueryBody},
    AppState,
};

/// A measure read from the `named_metrics` table.
pub(crate) struct NamedMetric {
    pub metric: String,
    pub unit: String,
    pub aggregates: Vec<String>,
}

fn bad(message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "bad_request", message)
}

fn not_found(message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "not_found", message)
}

fn require_user(user_id: Option<i64>) -> Result<i64, ApiError> {
    user_id.ok_or_else(|| {
        ApiError::new(
            StatusCode::FORBIDDEN,
            "forbidden",
            "this action needs a user-owned session or token",
        )
    })
}

fn required<'a>(args: &'a Value, key: &str) -> Result<&'a str, ApiError> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| bad(format!("`{key}` is required")))
}

/// A name that is stored and quoted back: letters, digits, `_` and `-`.
fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value.starts_with(|c: char| c.is_ascii_alphabetic())
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Look a named metric up; `None` is a primitive name.
pub(crate) async fn named_metric(
    pool: &SqlitePool,
    user_id: Option<i64>,
    name: &str,
) -> Result<Option<NamedMetric>, ApiError> {
    let Some(user_id) = user_id else {
        return Ok(None);
    };
    let row: Option<(String, String, String)> = sqlx::query_as(
        "SELECT metric, unit, aggregates FROM named_metrics WHERE name = ? AND user_id = ?",
    )
    .bind(name)
    .bind(user_id)
    .fetch_optional(pool)
    .await
    .map_err(ApiError::internal)?;
    let Some((metric, unit, aggregates)) = row else {
        return Ok(None);
    };
    let aggregates: Vec<String> = serde_json::from_str(&aggregates).map_err(ApiError::internal)?;
    Ok(Some(NamedMetric {
        metric,
        unit,
        aggregates,
    }))
}

async fn named_rows(pool: &SqlitePool, user_id: Option<i64>) -> Result<Vec<Value>, ApiError> {
    let Some(user_id) = user_id else {
        return Ok(Vec::new());
    };
    let rows: Vec<(String, String, String, String, String, i64)> = sqlx::query_as(
        "SELECT name, description, metric, unit, aggregates, updated_at FROM named_metrics \
         WHERE user_id = ? ORDER BY name",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
    .map_err(ApiError::internal)?;
    rows.into_iter()
        .map(
            |(name, description, metric, unit, aggregates, updated_at)| {
                let aggregates: Vec<String> =
                    serde_json::from_str(&aggregates).map_err(ApiError::internal)?;
                Ok(json!({
                    "name": name,
                    "description": description,
                    "metric": metric,
                    "unit": unit,
                    "aggregates": aggregates,
                    "updatedAt": updated_at,
                }))
            },
        )
        .collect()
}

async fn saved_rows(pool: &SqlitePool, user_id: Option<i64>) -> Result<Vec<Value>, ApiError> {
    let Some(user_id) = user_id else {
        return Ok(Vec::new());
    };
    let rows: Vec<(String, String, String, i64)> = sqlx::query_as(
        "SELECT name, description, query, updated_at FROM saved_queries \
         WHERE user_id = ? ORDER BY name",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
    .map_err(ApiError::internal)?;
    rows.into_iter()
        .map(|(name, description, query, updated_at)| {
            let query: Value = serde_json::from_str(&query).map_err(ApiError::internal)?;
            Ok(json!({
                "name": name,
                "description": description,
                "query": query,
                "updatedAt": updated_at,
            }))
        })
        .collect()
}

const PRICE_METRICS: [(&str, &str); 7] = [
    ("range", "high − low of one M1 bar"),
    (
        "true_range",
        "the widest of high − low, |high − previous close| and |low − previous close|",
    ),
    ("open_to_close", "close − open, signed"),
    ("high_from_open", "high − open"),
    ("low_from_open", "open − low"),
    ("abs_return", "|close − open|"),
    (
        "volume",
        "the sum of the bars' volume; `unit` does not apply",
    ),
];

const PRICE_UNITS: [(&str, &str); 4] = [
    ("price", "raw price units"),
    ("ticks", "one instrument tick"),
    (
        "pips",
        "ten ticks on a 3- or 5-decimal quote, one tick elsewhere",
    ),
    (
        "percent",
        "percent of the bucket's open; not applied to volume",
    ),
];

const PRICE_AGGREGATES: [(&str, &str); 10] = [
    ("count", "how many bars"),
    ("min", "the smallest value"),
    ("max", "the largest value"),
    ("mean", "the arithmetic mean"),
    ("median", "the 50th percentile"),
    ("p10", "the 10th percentile"),
    ("p25", "the 25th percentile"),
    ("p75", "the 75th percentile"),
    ("p90", "the 90th percentile"),
    ("stddev", "population standard deviation"),
];

const JOURNAL_MEASURES: [&str; 15] = [
    "count",
    "wins",
    "losses",
    "winRate",
    "avgWin",
    "avgLoss",
    "avgR",
    "expectancy",
    "profitFactor",
    "gross",
    "net",
    "maxDrawdown",
    "best",
    "worst",
    "costsUnknown",
];

/// `stats_describe`: the dimensions, measures and filters both statistics
/// engines understand, plus the named metrics and saved queries.
pub(crate) async fn describe(
    state: &AppState,
    token: &crate::api_tokens::TokenRow,
) -> Result<Value, ApiError> {
    let metrics = named_rows(state.reader(), token.user_id).await?;
    // A named metric is usable through `stats_query` (`read`); a saved body is
    // only runnable through `stats_saved` (`journal`), so a read token is not
    // shown a command it cannot run.
    let saved = if crate::mcp::scope_allows(token, "journal") {
        saved_rows(state.reader(), token.user_id).await?
    } else {
        Vec::new()
    };
    Ok(json!({
        "price": {
            "tool": "stats_query",
            "dimensions": [
                { "name": "session_hour", "needs": "filters.session" },
                { "name": "clock_hour" },
                { "name": "weekday" },
                { "name": "month" },
                { "name": "day" },
                { "name": "symbol" },
            ],
            "metrics": PRICE_METRICS.iter()
                .map(|(name, description)| json!({ "name": name, "description": description }))
                .collect::<Vec<_>>(),
            "units": PRICE_UNITS.iter()
                .map(|(name, description)| json!({ "name": name, "description": description }))
                .collect::<Vec<_>>(),
            "aggregates": PRICE_AGGREGATES.iter()
                .map(|(name, description)| json!({ "name": name, "description": description }))
                .collect::<Vec<_>>(),
            "filters": [
                { "name": "weekdays", "values": ["mon", "tue", "wed", "thu", "fri", "sat", "sun"] },
                { "name": "session", "description": "a configured session id" },
                { "name": "hours", "description": "half-open [from, to) over session hours, or clock hours without a session" },
                { "name": "exclude_days", "description": "YYYY-MM-DD local dates, e.g. holidays" },
            ],
            "limits": {
                "cells": oc_core::stats::CELL_CAP,
                "timezone": "IANA, e.g. Europe/London",
                "fromTo": "local dates, `to` exclusive",
            },
        },
        "journal": {
            "tool": "journal_stats",
            "group_by": crate::journal_api::GROUPS,
            "measures": JOURNAL_MEASURES,
            "filters": [
                { "name": "accounts", "description": "comma-separated account ids" },
                { "name": "symbol" },
                { "name": "tag" },
                { "name": "setup" },
                { "name": "side", "values": ["buy", "sell"] },
                { "name": "result", "values": ["win", "loss", "be"] },
                { "name": "source", "values": ["broker", "manual", "import", "backtest", "paper"] },
                { "name": "starred", "type": "boolean" },
                { "name": "from", "description": "epoch seconds, inclusive" },
                { "name": "to", "description": "epoch seconds, exclusive" },
            ],
            "openTrades": "excluded from every measure",
        },
        "metrics": metrics,
        "saved": saved,
    }))
}

/// `metric_define`: validate a measure with the query's own parsers and store
/// it. `name` is data — a metric can never shadow a primitive, so `stats_query`
/// resolution stays unambiguous.
pub(crate) async fn metric_define(
    state: &AppState,
    user_id: Option<i64>,
    args: &Value,
) -> Result<Value, ApiError> {
    let user_id = require_user(user_id)?;
    let name = required(args, "name")?;
    if !identifier(name) {
        return Err(bad(
            "`name` must be letters, digits, `_` or `-`, starting with a letter",
        ));
    }
    if oc_core::stats::Metric::NAMES.contains(&name) {
        return Err(bad(format!(
            "`{name}` is a built-in metric; pick another name"
        )));
    }
    let description = args
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned();
    let metric = required(args, "metric")?;
    oc_core::stats::Metric::parse(metric).map_err(bad)?;
    let unit = args.get("unit").and_then(Value::as_str).unwrap_or("price");
    oc_core::stats::Unit::parse(unit).map_err(bad)?;
    let aggregates: Vec<String> = match args.get("aggregates") {
        None | Some(Value::Null) => vec!["mean".to_owned()],
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| bad("`aggregates` must be strings"))
            })
            .collect::<Result<Vec<_>, _>>()?,
        Some(_) => return Err(bad("`aggregates` must be an array")),
    };
    if aggregates.is_empty() {
        return Err(bad("`aggregates` is empty"));
    }
    for aggregate in &aggregates {
        oc_core::stats::Aggregate::parse(aggregate).map_err(bad)?;
    }

    let now = crate::now_seconds();
    let aggregates_text = serde_json::to_string(&aggregates).map_err(ApiError::internal)?;
    // Select-then-write, not ON CONFLICT: the per-user unique key only exists
    // after `users` rebuilt the table (69.3); this works on both shapes.
    let existing: Option<String> =
        sqlx::query_scalar("SELECT name FROM named_metrics WHERE name = ? AND user_id = ?")
            .bind(name)
            .bind(user_id)
            .fetch_optional(&state.pool)
            .await
            .map_err(ApiError::internal)?;
    if existing.is_some() {
        sqlx::query(
            "UPDATE named_metrics SET description = ?, metric = ?, unit = ?, aggregates = ?, \
             updated_at = ? WHERE name = ? AND user_id = ?",
        )
        .bind(&description)
        .bind(metric)
        .bind(unit)
        .bind(&aggregates_text)
        .bind(now)
        .bind(name)
        .bind(user_id)
        .execute(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    } else {
        sqlx::query(
            "INSERT INTO named_metrics (name, description, metric, unit, aggregates, created_at, updated_at, user_id) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(name)
        .bind(&description)
        .bind(metric)
        .bind(unit)
        .bind(&aggregates_text)
        .bind(now)
        .bind(now)
        .bind(user_id)
        .execute(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    }

    Ok(json!({
        "defined": name,
        "description": description,
        "metric": metric,
        "unit": unit,
        "aggregates": aggregates,
        "updatedAt": now,
    }))
}

/// `stats_saved`: list, store, run or remove a named query. A stored body is
/// validated by `stats::spec_of`, the function the query itself uses.
pub(crate) async fn saved(
    state: &AppState,
    user_id: Option<i64>,
    args: &Value,
) -> Result<Value, ApiError> {
    let user_id = require_user(user_id)?;
    let action = args.get("action").and_then(Value::as_str).unwrap_or("list");
    match action {
        "list" => Ok(json!({ "saved": saved_rows(state.reader(), Some(user_id)).await? })),
        "save" => {
            let name = required(args, "name")?;
            if !identifier(name) {
                return Err(bad(
                    "`name` must be letters, digits, `_` or `-`, starting with a letter",
                ));
            }
            let query = args
                .get("query")
                .filter(|value| value.is_object())
                .ok_or_else(|| bad("`query` is required and must be the stats_query body"))?;
            let mut body: QueryBody =
                serde_json::from_value(query.clone()).map_err(|error| bad(error.to_string()))?;
            body.user_id = Some(user_id);
            // Validated now, so a stored query cannot be one that never runs.
            stats::spec_of(state, &body).await?;
            let description = args
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_owned();
            let now = crate::now_seconds();
            let existing: Option<String> =
                sqlx::query_scalar("SELECT name FROM saved_queries WHERE name = ? AND user_id = ?")
                    .bind(name)
                    .bind(user_id)
                    .fetch_optional(&state.pool)
                    .await
                    .map_err(ApiError::internal)?;
            if existing.is_some() {
                sqlx::query(
                    "UPDATE saved_queries SET description = ?, query = ?, updated_at = ? \
                     WHERE name = ? AND user_id = ?",
                )
                .bind(&description)
                .bind(query.to_string())
                .bind(now)
                .bind(name)
                .bind(user_id)
                .execute(&state.pool)
                .await
                .map_err(ApiError::internal)?;
            } else {
                sqlx::query(
                    "INSERT INTO saved_queries (name, description, query, created_at, updated_at, user_id) \
                     VALUES (?, ?, ?, ?, ?, ?)",
                )
                .bind(name)
                .bind(&description)
                .bind(query.to_string())
                .bind(now)
                .bind(now)
                .bind(user_id)
                .execute(&state.pool)
                .await
                .map_err(ApiError::internal)?;
            }
            Ok(json!({
                "saved": name,
                "description": description,
                "query": query,
                "updatedAt": now,
            }))
        }
        "run" => {
            let name = required(args, "name")?;
            let stored: Option<String> = sqlx::query_scalar(
                "SELECT query FROM saved_queries WHERE name = ? AND user_id = ?",
            )
            .bind(name)
            .bind(user_id)
            .fetch_optional(state.reader())
            .await
            .map_err(ApiError::internal)?;
            let Some(stored) = stored else {
                return Err(not_found(format!("no saved query {name:?}")));
            };
            let mut body: QueryBody = serde_json::from_str(&stored)
                .map_err(|error| bad(format!("the stored query no longer parses: {error}")))?;
            body.user_id = Some(user_id);
            let report = state
                .within_query_budget(async { stats::run(state, body).await })
                .await?;
            let mut value = serde_json::to_value(report).map_err(ApiError::internal)?;
            value["saved"] = json!(name);
            Ok(value)
        }
        "remove" => {
            let name = required(args, "name")?;
            sqlx::query("DELETE FROM saved_queries WHERE name = ? AND user_id = ?")
                .bind(name)
                .bind(user_id)
                .execute(&state.pool)
                .await
                .map_err(ApiError::internal)?;
            Ok(json!({ "removed": name }))
        }
        other => Err(bad(format!(
            "unknown action {other:?}; expected list, save, run or remove"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The describe lists must be the engine's lists, not a copy that drifts.
    #[test]
    fn the_described_names_are_the_engine_names() {
        let metrics: Vec<&str> = PRICE_METRICS.iter().map(|(name, _)| *name).collect();
        assert_eq!(metrics, oc_core::stats::Metric::NAMES);
        let units: Vec<&str> = PRICE_UNITS.iter().map(|(name, _)| *name).collect();
        assert_eq!(units, oc_core::stats::Unit::NAMES);
        let aggregates: Vec<&str> = PRICE_AGGREGATES.iter().map(|(name, _)| *name).collect();
        assert_eq!(aggregates, oc_core::stats::Aggregate::NAMES);
        let stats = serde_json::to_value(oc_core::journal_stats::Stats::empty()).expect("stats");
        let mut measures = JOURNAL_MEASURES.to_vec();
        measures.sort_unstable();
        let mut fields: Vec<String> = stats
            .as_object()
            .expect("object")
            .keys()
            .filter(|key| key.as_str() != "equity")
            .cloned()
            .collect();
        fields.sort_unstable();
        assert_eq!(measures, fields);
    }

    #[tokio::test]
    async fn a_missing_user_does_not_see_or_edit_every_users_registry() {
        let pool = crate::db::open_memory().await.expect("db");
        let owner = crate::users::ensure_owner(&pool, "owner")
            .await
            .expect("owner");
        sqlx::query(
            "INSERT INTO named_metrics (name, description, metric, unit, aggregates, \
             created_at, updated_at, user_id) VALUES ('mine', 'mine', 'range', 'price', '[\"mean\"]', 1, 1, ?)",
        )
        .bind(owner)
        .execute(&pool)
        .await
        .expect("metric");
        let query = r#"{"symbols":["EURUSD"],"from":"2026-01-01","to":"2026-02-01","metric":"range","group_by":"day"}"#;
        sqlx::query(
            "INSERT INTO saved_queries (name, description, query, created_at, updated_at, user_id) \
             VALUES ('mysaved', 'mine', ?, 1, 1, ?)",
        )
        .bind(query)
        .bind(owner)
        .execute(&pool)
        .await
        .expect("saved");
        assert!(
            named_rows(&pool, None).await.expect("rows").is_empty(),
            "a missing user must not list every user's named metrics"
        );
        assert!(
            saved_rows(&pool, None).await.expect("rows").is_empty(),
            "a missing user must not list every user's saved queries"
        );
        let state = AppState::new(pool.clone(), "secret");
        assert!(
            metric_define(
                &state,
                None,
                &json!({ "name": "mine", "metric": "range", "unit": "price", "aggregates": ["mean"] }),
            )
            .await
            .is_err(),
            "a missing user must not overwrite another user's metric"
        );
        assert!(
            saved(
                &state,
                None,
                &json!({ "action": "remove", "name": "mysaved" })
            )
            .await
            .is_err(),
            "a missing user must not remove another user's saved query"
        );
        let still: String =
            sqlx::query_scalar("SELECT description FROM saved_queries WHERE name = 'mysaved'")
                .fetch_one(&pool)
                .await
                .expect("row");
        assert_eq!(still, "mine");
    }

    #[test]
    fn a_stored_name_is_an_identifier_not_a_statement() {
        assert!(identifier("london_open_volatility"));
        assert!(identifier("r-3"));
        for bad in ["", "1range", "range; drop table trades", "a b", "../x"] {
            assert!(!identifier(bad), "{bad}");
        }
    }
}

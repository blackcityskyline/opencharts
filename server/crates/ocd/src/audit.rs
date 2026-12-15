//! Append-only audit log (docs/ROADMAP.md → 39.4).
//!
//! Every security-relevant action writes exactly one row. `detail_json` passes
//! a redactor first: an object key that looks like `password`, `pin`, `token`,
//! `secret` or `key` is dropped, at any depth. This module never issues an
//! update or a delete statement, and no route could issue one;
//! `tests/audit.rs` scans this file to keep it that way.

use axum::{
    extract::{Query, State},
    http::StatusCode,
    Extension, Json,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sqlx::SqlitePool;

use crate::{
    auth::{ApiError, AuthInfo},
    AppState,
};

/// `owner` for a password session, `network:<ip>` for an open network,
/// `system` when a job (not a request) writes the row.
pub fn actor(auth: Option<&AuthInfo>) -> String {
    auth.map(AuthInfo::actor)
        .unwrap_or_else(|| "system".to_owned())
}

/// The keys the redactor refuses, matched case-insensitively as substrings.
const SENSITIVE: [&str; 5] = ["password", "pin", "token", "secret", "key"];

fn sensitive(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    SENSITIVE.iter().any(|needle| key.contains(needle))
}

/// Drop sensitive fields at every depth. Arrays keep their shape; an object
/// inside one is cleaned the same way.
pub fn redact(value: Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .filter(|(key, _)| !sensitive(key))
                .map(|(key, value)| (key, redact(value)))
                .collect::<Map<String, Value>>(),
        ),
        Value::Array(items) => Value::Array(items.into_iter().map(redact).collect()),
        other => other,
    }
}

/// One row. `actor` is `owner`, `network:<ip>` or `system`.
pub async fn record(
    pool: &SqlitePool,
    actor: &str,
    action: &str,
    account_id: Option<&str>,
    detail: Value,
    result: &str,
) -> Result<(), sqlx::Error> {
    record_for(pool, None, actor, action, account_id, detail, result).await
}

/// One row for one user (69.3): the log list reads only the caller's rows.
pub async fn record_for(
    pool: &SqlitePool,
    user_id: Option<i64>,
    actor: &str,
    action: &str,
    account_id: Option<&str>,
    detail: Value,
    result: &str,
) -> Result<(), sqlx::Error> {
    let detail = redact(detail).to_string();
    sqlx::query(
        "INSERT INTO audit (ts, actor, action, account_id, detail_json, result, user_id) \
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(crate::now_seconds())
    .bind(actor)
    .bind(action)
    .bind(account_id)
    .bind(detail)
    .bind(result)
    .bind(user_id)
    .execute(pool)
    .await?;
    Ok(())
}

#[derive(Deserialize)]
pub struct ListQuery {
    #[serde(default)]
    pub from: Option<i64>,
    #[serde(default)]
    pub limit: Option<i64>,
}

type Row = (i64, i64, String, String, Option<String>, String, String);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditRow {
    pub id: i64,
    pub ts: i64,
    pub actor: String,
    pub action: String,
    pub account_id: Option<String>,
    pub detail: Value,
    pub result: String,
}

/// `GET /api/audit?from=&limit=`: newest first. `from` is the oldest timestamp
/// returned; `limit` defaults to 100 and is capped at 1000.
pub async fn list(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Query(query): Query<ListQuery>,
) -> Result<Json<Vec<AuditRow>>, ApiError> {
    // 51.5: the log carries every agent's tool arguments and account ids, so
    // only the owner's session reads it; a bearer token never does.
    if !auth.as_ref().is_some_and(|auth| auth.0.is_session()) {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "forbidden",
            "the audit log is visible to the owner's session only",
        ));
    }
    // 69.3: only the caller's own rows — another user's session never reads
    // this user's tool arguments or account ids.
    let user_id =
        crate::auth::acting_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let limit = query.limit.unwrap_or(100).clamp(1, 1_000);
    let from = query.from.unwrap_or(i64::MIN);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, ts, actor, action, account_id, detail_json, result FROM audit \
         WHERE ts >= ? AND user_id = ? ORDER BY ts DESC, id DESC LIMIT ?",
    )
    .bind(from)
    .bind(user_id)
    .bind(limit)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    Ok(Json(
        rows.into_iter()
            .map(
                |(id, ts, actor, action, account_id, detail, result)| AuditRow {
                    id,
                    ts,
                    actor,
                    action,
                    account_id,
                    detail: serde_json::from_str(&detail).unwrap_or_else(|_| json!({})),
                    result,
                },
            )
            .collect(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_redactor_drops_sensitive_keys_at_every_depth() {
        let cleaned = redact(json!({
            "label": "FTMO",
            "password": "hunter2",
            "nested": {
                "pin": "123456",
                "items": [
                    {"apiToken": "abc", "keep": 1},
                    {"secretValue": "x", "also": true}
                ]
            },
            "apiKeyId": "looks sensitive",
            "monkey": "the substring rule is broad on purpose",
        }));
        assert_eq!(
            cleaned,
            json!({
                "label": "FTMO",
                "nested": {
                    "items": [
                        {"keep": 1},
                        {"also": true}
                    ]
                },
            })
        );
    }
}

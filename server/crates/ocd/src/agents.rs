//! Agent identity, quotas and rate limits (docs/ROADMAP.md → 51.5).
//!
//! Every API token is an agent: a kind, the accounts it may see, a per-minute
//! rate limit and a daily call quota. Admission is two conditional `UPDATE`s,
//! so two concurrent calls cannot both take the last slot: neither a count of
//! finished rows nor a read-then-write. Audit rows carry `agent:<id>`, so
//! refusals are as visible as successes.
//!
//! Visibility: a configured account is in scope when the agent's list is empty
//! (every account) or names it; a lab account only ever belongs to its token
//! (52.6). An accountless trade belongs to the owner, so only an unrestricted
//! agent sees one.

use axum::http::StatusCode;
use serde_json::json;

use crate::{api_tokens::TokenRow, audit, auth::ApiError, AppState};

/// The kinds a client can pick; free text is refused.
pub const KINDS: [&str; 3] = ["assistant", "strategy", "script"];

/// Refusal rows are capped per agent per minute: an agent that keeps hammering
/// a spent quota must not be able to grow the audit table without bound.
const REFUSALS_PER_MINUTE: i64 = 5;

pub(crate) fn actor(id: &str) -> String {
    format!("agent:{id}")
}

/// `YYYY-MM-DD` in UTC: the day a quota window belongs to.
pub(crate) fn utc_day(now: i64) -> String {
    chrono::DateTime::from_timestamp(now, 0)
        .unwrap_or_default()
        .format("%Y-%m-%d")
        .to_string()
}

/// What a token may read. `accounts` includes the token's own labs;
/// `unassigned` says whether accountless trades (owner imports) are in scope.
pub(crate) struct Visible {
    pub accounts: Vec<String>,
    pub unassigned: bool,
}

/// The next UTC midnight: the moment a daily quota resets.
pub(crate) fn quota_reset(now: i64) -> (i64, String) {
    let resets = now - now.rem_euclid(86_400) + 86_400;
    let label = chrono::DateTime::from_timestamp(resets, 0)
        .map(|moment| moment.format("%Y-%m-%dT%H:%M:%SZ").to_string())
        .unwrap_or_else(|| resets.to_string());
    (resets, label)
}

/// The admission check: refuses when the agent is over its per-minute limit or
/// its daily quota, and takes one slot of each. `Ok(())` means the call runs.
pub(crate) async fn admit(state: &AppState, token: &TokenRow) -> Result<(), ApiError> {
    let now = crate::now_seconds();
    // Rate limit: its own counter, so a burst of parallel calls cannot all see
    // "under the limit" before any of them is written.
    if token.rate_limit_per_minute > 0 {
        let minute = now / 60;
        let counted = sqlx::query(
            "UPDATE api_tokens SET minute_start = ?, \
             calls_minute = CASE WHEN minute_start = ? THEN calls_minute + 1 ELSE 1 END \
             WHERE id = ? AND (rate_limit_per_minute = 0 OR minute_start != ? \
             OR calls_minute < rate_limit_per_minute)",
        )
        .bind(minute)
        .bind(minute)
        .bind(&token.id)
        .bind(minute)
        .execute(&state.pool)
        .await
        .map_err(ApiError::internal)?;
        if counted.rows_affected() == 0 {
            still_there(state, token).await?;
            return Err(ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                format!(
                    "the agent allows {} calls per minute",
                    token.rate_limit_per_minute
                ),
            ));
        }
    }
    let today = utc_day(now);
    let counted = sqlx::query(
        "UPDATE api_tokens SET calls_day = ?, \
         calls_today = CASE WHEN calls_day = ? THEN calls_today + 1 ELSE 1 END \
         WHERE id = ? AND (daily_quota = 0 OR calls_day != ? OR calls_today < daily_quota)",
    )
    .bind(&today)
    .bind(&today)
    .bind(&token.id)
    .bind(&today)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    if counted.rows_affected() == 0 {
        still_there(state, token).await?;
        let (_resets, reset) = quota_reset(now);
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "quota_exhausted",
            format!(
                "the agent has used its {} calls for {today}; resets at {reset}",
                token.daily_quota
            ),
        ));
    }
    Ok(())
}

/// Zero updated rows can also mean the row was deleted between lookup and the
/// `UPDATE`: that is a revoked token, not a spent quota.
async fn still_there(state: &AppState, token: &TokenRow) -> Result<(), ApiError> {
    let alive: Option<i64> = sqlx::query_scalar("SELECT 1 FROM api_tokens WHERE id = ?")
        .bind(&token.id)
        .fetch_optional(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    match alive {
        Some(_) => Ok(()),
        None => Err(ApiError::unauthorized()),
    }
}

/// The accounts a token may read. Its own labs are always included (52.6);
/// a foreign lab id in `allowed_accounts` never is.
pub(crate) async fn visible_accounts(
    state: &AppState,
    token: &TokenRow,
) -> Result<Visible, ApiError> {
    // 69.3: visibility is the token owner's accounts first, the allow-list
    // second. An unrestricted token sees only its owner's rows, never all.
    let mut accounts: Vec<String> = if token.allowed_accounts.is_empty() {
        sqlx::query_scalar("SELECT id FROM accounts WHERE lab_owner IS NULL AND user_id IS ?")
            .bind(token.user_id)
            .fetch_all(state.reader())
            .await
            .map_err(ApiError::internal)?
    } else {
        let marks = vec!["?"; token.allowed_accounts.len()].join(", ");
        let sql = format!(
            "SELECT id FROM accounts WHERE lab_owner IS NULL AND user_id IS ? AND id IN ({marks})"
        );
        let mut query = sqlx::query_scalar(&sql).bind(token.user_id);
        for id in &token.allowed_accounts {
            query = query.bind(id);
        }
        query
            .fetch_all(state.reader())
            .await
            .map_err(ApiError::internal)?
    };
    let own: Vec<String> =
        sqlx::query_scalar("SELECT id FROM accounts WHERE lab_owner = ? AND user_id IS ?")
            .bind(&token.id)
            .bind(token.user_id)
            .fetch_all(state.reader())
            .await
            .map_err(ApiError::internal)?;
    accounts.extend(own);
    Ok(Visible {
        accounts,
        unassigned: token.allowed_accounts.is_empty(),
    })
}

/// A configured account is visible when the token's list names it (an empty
/// list means every account). A lab account belongs to its token alone.
pub(crate) async fn account_visible(
    state: &AppState,
    token: &TokenRow,
    id: &str,
) -> Result<bool, ApiError> {
    let row: Option<(Option<String>, Option<i64>)> =
        sqlx::query_as("SELECT lab_owner, user_id FROM accounts WHERE id = ?")
            .bind(id)
            .fetch_optional(state.reader())
            .await
            .map_err(ApiError::internal)?;
    Ok(match row {
        Some((Some(owner), user_id)) => owner == token.id && user_id == token.user_id,
        Some((None, user_id)) => {
            user_id == token.user_id
                && (token.allowed_accounts.is_empty()
                    || token.allowed_accounts.iter().any(|held| held == id))
        }
        _ => false,
    })
}

/// One call the agent made, for the Settings list.
pub(crate) async fn recent_calls(
    pool: &sqlx::SqlitePool,
    id: &str,
    limit: i64,
) -> Result<Vec<serde_json::Value>, sqlx::Error> {
    let rows: Vec<(i64, String, String)> = sqlx::query_as(
        "SELECT ts, detail_json, result FROM audit \
         WHERE actor = ? AND action = 'mcp.call' ORDER BY ts DESC, id DESC LIMIT ?",
    )
    .bind(actor(id))
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(ts, detail, result)| {
            let tool = serde_json::from_str::<serde_json::Value>(&detail)
                .ok()
                .and_then(|value| {
                    value
                        .get("tool")
                        .and_then(|tool| tool.as_str())
                        .map(str::to_owned)
                })
                .unwrap_or_default();
            json!({ "ts": ts, "tool": tool, "result": result })
        })
        .collect())
}

/// Record a refused call, at most `REFUSALS_PER_MINUTE` rows per agent. The
/// refusal is audited with the agent id and the same fields a call has.
pub(crate) async fn refuse(
    state: &AppState,
    token: &TokenRow,
    tool: &str,
    args: &serde_json::Value,
    error: &ApiError,
) -> serde_json::Value {
    record_refusal(state, token, tool, args, error).await;
    let (code, message, _) = error.parts();
    json!({
        "isError": true,
        "content": [{
            "type": "text",
            "text": json!({ "error": { "code": code, "message": message } }).to_string(),
        }],
    })
}

/// The same refusal for a JSON-RPC method that is not `tools/call`.
pub(crate) async fn refuse_rpc(
    state: &AppState,
    token: &TokenRow,
    method: &str,
    error: &ApiError,
) -> serde_json::Value {
    record_refusal(state, token, method, &json!({}), error).await;
    let (code, message, _) = error.parts();
    json!({ "code": -32000, "message": message, "data": { "code": code } })
}

async fn record_refusal(
    state: &AppState,
    token: &TokenRow,
    tool: &str,
    args: &serde_json::Value,
    error: &ApiError,
) {
    let recent: Result<i64, _> = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit WHERE actor = ? AND action = 'mcp.call' \
         AND result = 'refused' AND ts > ?",
    )
    .bind(actor(&token.id))
    .bind(crate::now_seconds() - 60)
    .fetch_one(&state.pool)
    .await;
    match recent {
        Ok(count) if count >= REFUSALS_PER_MINUTE => return,
        Ok(_) => {}
        Err(error) => {
            tracing::warn!("refusal count failed: {error}");
            return;
        }
    }
    let (code, _, _) = error.parts();
    if let Err(error) = audit::record_for(
        &state.pool,
        token.user_id,
        &actor(&token.id),
        "mcp.call",
        None,
        json!({ "tool": tool, "arguments": args, "reason": code }),
        "refused",
    )
    .await
    {
        tracing::warn!("audit write failed for a refused mcp.call: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_audit_actor_is_the_agent_id() {
        assert_eq!(actor("a1b2"), "agent:a1b2");
        assert!(KINDS.contains(&"assistant"));
        assert!(!KINDS.contains(&"owner"));
        assert_eq!(utc_day(1_774_224_000), "2026-03-23");
    }
}

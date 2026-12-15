//! Key-value storage for sync (docs/BACKEND.md → Key-value).
//!
//! Values are opaque to the server. `rev` starts at 1 and increments on every
//! write; a client that sends `baseRev` gets 409 with the current record when
//! another device has moved on, so it can merge instead of overwriting blind.

use axum::{
    extract::{rejection::JsonRejection, Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Extension, Json,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::SqlitePool;

use crate::{
    auth::{ApiError, AuthInfo},
    now_seconds, AppState, ServerEvent,
};

/// 51.12: `api_tokens::require` classifies this path from the raw URI, so
/// `oc%5Fwatch` would reach the handler as the real key under a `journal`
/// scope. The handler sees the decoded key, which is the one written, so the
/// admin gate belongs here as well.
fn admin_key(key: &str) -> bool {
    key == "oc_watch" || key == "oc_proxy"
}

/// The user a kv handler acts for (69.3), via `auth::acting_user`.
async fn handler_user(state: &AppState, auth: Option<&AuthInfo>) -> Result<i64, ApiError> {
    crate::auth::acting_user(state, auth).await
}

/// A bearer token may not write an admin key; a cookie session and an
/// open-network client keep the access they had.
fn refuse_token(auth: Option<&AuthInfo>, key: &str) -> Result<(), ApiError> {
    if !admin_key(key) || !auth.is_some_and(|info| info.token_id().is_some()) {
        return Ok(());
    }
    Err(ApiError::new(
        StatusCode::FORBIDDEN,
        "session_required",
        "only a password session may change the watch or proxy setting",
    ))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyMeta {
    key: String,
    rev: i64,
    updated_at: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyValue {
    key: String,
    value: String,
    rev: i64,
    updated_at: i64,
}

#[derive(Deserialize)]
pub struct ListQuery {
    #[serde(default)]
    prefix: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PutBody {
    value: String,
    #[serde(default)]
    base_rev: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteBody {
    #[serde(default)]
    base_rev: Option<i64>,
}

pub async fn list(
    State(state): State<AppState>,
    Query(query): Query<ListQuery>,
    auth: Option<Extension<AuthInfo>>,
) -> Result<Json<Vec<KeyMeta>>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let rows: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT key, rev, updated_at FROM kv
         WHERE user_id = ? AND deleted = 0 AND substr(key, 1, length(?)) = ?
         ORDER BY key",
    )
    .bind(user_id)
    .bind(&query.prefix)
    .bind(&query.prefix)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    Ok(Json(
        rows.into_iter()
            .map(|(key, rev, updated_at)| KeyMeta {
                key,
                rev,
                updated_at,
            })
            .collect(),
    ))
}

/// The stored value of one key, for the server's own reads (sessions, 38.4).
///
/// `Some(user_id)` is a strict scope. `None` is the owner's rows plus legacy
/// rows no `user_id` was ever stamped on — the server's own settings read
/// (proxy, sessions, capture) and test seeds written before 69.3. Handlers
/// always pass their resolved user.
pub async fn get_value(
    pool: &SqlitePool,
    user_id: Option<i64>,
    key: &str,
) -> Result<Option<String>, sqlx::Error> {
    let row: Option<(String,)> = match user_id {
        Some(user_id) => {
            sqlx::query_as("SELECT value FROM kv WHERE user_id = ? AND key = ? AND deleted = 0")
                .bind(user_id)
                .bind(key)
                .fetch_optional(pool)
                .await?
        }
        None => {
            let owner = crate::users::owner_id_by_name(pool, &crate::sources::owner()).await?;
            sqlx::query_as(
                "SELECT value FROM kv WHERE key = ? AND deleted = 0 \
                 AND (user_id IS NULL OR user_id = ?)",
            )
            .bind(key)
            .bind(owner)
            .fetch_optional(pool)
            .await?
        }
    };
    Ok(row.map(|(value,)| value))
}

pub async fn get(
    State(state): State<AppState>,
    Path(key): Path<String>,
    auth: Option<Extension<AuthInfo>>,
) -> Result<Json<KeyValue>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let row: Option<(String, i64, i64)> = sqlx::query_as(
        "SELECT value, rev, updated_at FROM kv WHERE user_id = ? AND key = ? AND deleted = 0",
    )
    .bind(user_id)
    .bind(&key)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    let (value, rev, updated_at) = row.ok_or_else(not_found)?;
    Ok(Json(KeyValue {
        key,
        value,
        rev,
        updated_at,
    }))
}

pub async fn put(
    State(state): State<AppState>,
    Path(key): Path<String>,
    auth: Option<Extension<AuthInfo>>,
    payload: Result<Json<PutBody>, JsonRejection>,
) -> Result<Response, ApiError> {
    refuse_token(auth.as_ref().map(|Extension(info)| info), &key)?;
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let Json(body) = payload.map_err(|_| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_request",
            r#"expected {"value": "...", "baseRev": 1}"#,
        )
    })?;
    let now = now_seconds();
    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;

    // A tombstone still carries its rev, so a recreate continues from there.
    let current: Option<(String, i64, i64, bool)> = sqlx::query_as(
        "SELECT value, rev, updated_at, deleted FROM kv WHERE user_id = ? AND key = ?",
    )
    .bind(user_id)
    .bind(&key)
    .fetch_optional(&mut *tx)
    .await
    .map_err(ApiError::internal)?;

    let rev = match current {
        Some((value, rev, updated_at, deleted)) => {
            if body.base_rev.is_some_and(|base| base != rev) {
                // A deleted key has no value to merge with: report `current:
                // null` so the client creates instead of retrying a dead rev.
                return Ok(if deleted {
                    conflict_missing(&key)
                } else {
                    conflict(&key, &value, rev, updated_at)
                });
            }
            sqlx::query(
                "UPDATE kv SET value = ?, rev = ?, updated_at = ?, deleted = 0 \
                 WHERE user_id = ? AND key = ?",
            )
            .bind(&body.value)
            .bind(rev + 1)
            .bind(now)
            .bind(user_id)
            .bind(&key)
            .execute(&mut *tx)
            .await
            .map_err(ApiError::internal)?;
            rev + 1
        }
        None => {
            if body.base_rev.is_some() {
                return Ok(conflict_missing(&key));
            }
            sqlx::query(
                "INSERT INTO kv (user_id, key, value, rev, updated_at) VALUES (?, ?, ?, 1, ?)",
            )
            .bind(user_id)
            .bind(&key)
            .bind(&body.value)
            .bind(now)
            .execute(&mut *tx)
            .await
            .map_err(ApiError::internal)?;
            1
        }
    };
    tx.commit().await.map_err(ApiError::internal)?;
    // The strategy file and the alert drawings are MCP resources; every writer
    // (UI, CLI, agent) goes through this route or the drawings writer, so the
    // notification is published here and not per caller (51.2).
    if key == crate::mcp_resources::STRATEGY_KEY {
        state.resource_changed(crate::mcp_resources::STRATEGY_URI);
    } else if key.starts_with(crate::mcp::DRAWINGS) {
        state.resource_changed(crate::mcp_resources::ALERTS_URI);
    }
    state.announce(ServerEvent::Kv {
        key: key.clone(),
        rev,
        user_id,
    });
    Ok(Json(json!({ "rev": rev })).into_response())
}

pub async fn delete(
    State(state): State<AppState>,
    Path(key): Path<String>,
    auth: Option<Extension<AuthInfo>>,
    payload: Option<Json<DeleteBody>>,
) -> Result<Response, ApiError> {
    refuse_token(auth.as_ref().map(|Extension(info)| info), &key)?;
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let base_rev = payload.and_then(|Json(body)| body.base_rev);
    let now = now_seconds();
    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;

    let current: Option<(String, i64, i64)> = sqlx::query_as(
        "SELECT value, rev, updated_at FROM kv WHERE user_id = ? AND key = ? AND deleted = 0",
    )
    .bind(user_id)
    .bind(&key)
    .fetch_optional(&mut *tx)
    .await
    .map_err(ApiError::internal)?;
    let Some((value, rev, updated_at)) = current else {
        return Err(not_found());
    };
    if base_rev.is_some_and(|base| base != rev) {
        return Ok(conflict(&key, &value, rev, updated_at));
    }

    let next = rev + 1;
    sqlx::query(
        "UPDATE kv SET value = '', rev = ?, updated_at = ?, deleted = 1 \
         WHERE user_id = ? AND key = ?",
    )
    .bind(next)
    .bind(now)
    .bind(user_id)
    .bind(&key)
    .execute(&mut *tx)
    .await
    .map_err(ApiError::internal)?;
    tx.commit().await.map_err(ApiError::internal)?;

    // A deleted strategy row or alert drawing is still a change to the
    // resource; publish before the key moves into the event (51.2).
    if key == crate::mcp_resources::STRATEGY_KEY {
        state.resource_changed(crate::mcp_resources::STRATEGY_URI);
    } else if key.starts_with(crate::mcp::DRAWINGS) {
        state.resource_changed(crate::mcp_resources::ALERTS_URI);
    }
    // The tombstone's rev is the new base for anyone recreating the key.
    state.announce(ServerEvent::Kv {
        key,
        rev: next,
        user_id,
    });
    Ok(StatusCode::NO_CONTENT.into_response())
}

fn not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "not_found", "no such key")
}

fn conflict(key: &str, value: &str, rev: i64, updated_at: i64) -> Response {
    (
        StatusCode::CONFLICT,
        Json(json!({
            "error": { "code": "conflict", "message": "baseRev is stale" },
            "current": { "key": key, "value": value, "rev": rev, "updatedAt": updated_at }
        })),
    )
        .into_response()
}

fn conflict_missing(key: &str) -> Response {
    (
        StatusCode::CONFLICT,
        Json(json!({
            "error": { "code": "conflict", "message": "key does not exist" },
            "current": serde_json::Value::Null,
            "key": key
        })),
    )
        .into_response()
}

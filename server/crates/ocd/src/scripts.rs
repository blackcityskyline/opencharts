//! Scripts with versions (docs/ROADMAP.md → 73.1).
//!
//! One model for saved indicator scripts: a script row plus numbered,
//! immutable source versions. A save names the version it was made from, so a
//! stale save answers 409 with the current version and never overwrites
//! (like settings, 37). Text identical to the latest version creates no
//! version. Every query is filtered by `user_id` (69.x), and the old
//! `oc_scripts` kv entry is imported once as version 1 of each script.

use std::collections::HashSet;

use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Extension, Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{Sqlite, Transaction};

use crate::{
    auth::{ApiError, AuthInfo},
    now_seconds, AppState,
};

pub const LEGACY_KEY: &str = "oc_scripts";

/// Who is saving: the owner's session or a bearer token (`agent:<id>`).
#[derive(Debug, Clone)]
pub struct Actor {
    pub user_id: i64,
    pub author: String,
}

impl Actor {
    pub(crate) fn token(token: &crate::api_tokens::TokenRow) -> Result<Self, ApiError> {
        let user_id = token.user_id.ok_or_else(ApiError::unauthorized)?;
        Ok(Self {
            user_id,
            author: format!("agent:{}", token.id),
        })
    }
}

async fn actor(state: &AppState, auth: Option<&AuthInfo>) -> Result<Actor, ApiError> {
    let user_id = crate::auth::acting_user(state, auth).await?;
    let author = match auth.and_then(AuthInfo::token_id) {
        Some(id) => format!("agent:{id}"),
        None => "owner".to_owned(),
    };
    Ok(Actor { user_id, author })
}

fn bad(message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "bad_request", message)
}

fn not_found(id: &str) -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "not_found",
        format!("no script {id:?}"),
    )
}

fn too_large(bytes: usize, cap: usize) -> ApiError {
    ApiError::new(
        StatusCode::PAYLOAD_TOO_LARGE,
        "too_large",
        format!("the source is {bytes} bytes; the cap is {cap}"),
    )
}

fn new_id() -> String {
    crate::api_tokens::random_hex::<16>().unwrap_or_else(|_| {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        format!("script-{nanos}-{}", std::process::id())
    })
}

fn sha256_hex(source: &str) -> String {
    let digest = Sha256::digest(source.as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

struct ScriptRow {
    id: String,
    name: String,
    kind: String,
    applied_version: Option<i64>,
    created_at: i64,
}

struct VersionRow {
    id: String,
    number: i64,
    source: String,
    message: String,
    author: String,
    parent: Option<i64>,
    sha256: String,
    label: Option<String>,
    created_at: i64,
}

fn version_json(row: &VersionRow) -> Value {
    json!({
        "id": row.id,
        "number": row.number,
        "source": row.source,
        "message": row.message,
        "author": row.author,
        "parent": row.parent,
        "sha256": row.sha256,
        "label": row.label,
        "createdAt": row.created_at,
    })
}

async fn script_row(
    pool: &sqlx::SqlitePool,
    user_id: i64,
    id: &str,
) -> Result<Option<ScriptRow>, ApiError> {
    let row: Option<(String, String, String, Option<i64>, i64)> = sqlx::query_as(
        "SELECT id, name, kind, applied_version, created_at \
         FROM scripts WHERE id = ? AND user_id = ?",
    )
    .bind(id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
    .map_err(ApiError::internal)?;
    Ok(
        row.map(|(id, name, kind, applied_version, created_at)| ScriptRow {
            id,
            name,
            kind,
            applied_version,
            created_at,
        }),
    )
}

fn version_of(
    row: (
        String,
        i64,
        String,
        String,
        String,
        Option<i64>,
        String,
        Option<String>,
        i64,
    ),
) -> VersionRow {
    VersionRow {
        id: row.0,
        number: row.1,
        source: row.2,
        message: row.3,
        author: row.4,
        parent: row.5,
        sha256: row.6,
        label: row.7,
        created_at: row.8,
    }
}

async fn versions_of(
    pool: &sqlx::SqlitePool,
    user_id: i64,
    script_id: &str,
) -> Result<Vec<VersionRow>, ApiError> {
    let rows: Vec<(
        String,
        i64,
        String,
        String,
        String,
        Option<i64>,
        String,
        Option<String>,
        i64,
    )> = sqlx::query_as(
        "SELECT id, number, source, message, author, parent, sha256, label, created_at \
         FROM script_versions WHERE script_id = ? AND user_id = ? ORDER BY number",
    )
    .bind(script_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
    .map_err(ApiError::internal)?;
    Ok(rows.into_iter().map(version_of).collect())
}

async fn detail_for(state: &AppState, user_id: i64, id: &str) -> Result<Value, ApiError> {
    let script = script_row(&state.pool, user_id, id)
        .await?
        .ok_or_else(|| not_found(id))?;
    let versions = versions_of(&state.pool, user_id, id).await?;
    let latest = versions.last().map_or(Value::Null, version_json);
    Ok(json!({
        "id": script.id,
        "name": script.name,
        "kind": script.kind,
        "createdAt": script.created_at,
        "appliedVersion": script.applied_version,
        "latestVersion": versions.last().map(|version| version.number),
        "versions": versions.iter().map(version_json).collect::<Vec<_>>(),
        "latest": latest,
    }))
}

async fn ensure_imported(state: &AppState, user_id: i64) -> Result<usize, ApiError> {
    let marker = format!("scripts_imported:{user_id}");
    let done: Option<(String,)> = sqlx::query_as("SELECT value FROM meta WHERE key = ?")
        .bind(&marker)
        .fetch_optional(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    if done.is_some() {
        return Ok(0);
    }
    let raw = crate::kv::get_value(&state.pool, Some(user_id), LEGACY_KEY)
        .await
        .map_err(ApiError::internal)?;
    let mut imported = 0;
    if let Some(raw) = raw {
        match serde_json::from_str::<Value>(&raw) {
            Ok(Value::Array(items)) => {
                let now = now_seconds();
                let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;
                for item in items {
                    let Some(object) = item.as_object() else {
                        continue;
                    };
                    let Some(id) = object.get("id").and_then(Value::as_str) else {
                        continue;
                    };
                    if id.is_empty() {
                        continue;
                    }
                    let name = object
                        .get("name")
                        .and_then(Value::as_str)
                        .filter(|name| !name.trim().is_empty())
                        .unwrap_or(id);
                    let kind = object
                        .get("kind")
                        .and_then(Value::as_str)
                        .filter(|kind| !kind.trim().is_empty())
                        .unwrap_or("indicator");
                    let source = object
                        .get("source")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    let existing: Option<(String,)> =
                        sqlx::query_as("SELECT id FROM scripts WHERE id = ? AND user_id = ?")
                            .bind(id)
                            .bind(user_id)
                            .fetch_optional(&mut *tx)
                            .await
                            .map_err(ApiError::internal)?;
                    if existing.is_some() {
                        continue;
                    }
                    sqlx::query(
                        "INSERT INTO scripts (id, user_id, name, kind, applied_version, created_at) \
                         VALUES (?, ?, ?, ?, 1, ?)",
                    )
                    .bind(id)
                    .bind(user_id)
                    .bind(name)
                    .bind(kind)
                    .bind(now)
                    .execute(&mut *tx)
                    .await
                    .map_err(ApiError::internal)?;
                    sqlx::query(
                        "INSERT INTO script_versions (id, user_id, script_id, number, source, \
                         message, author, parent, sha256, label, created_at) \
                         VALUES (?, ?, ?, 1, ?, 'imported from oc_scripts', 'import', NULL, ?, NULL, ?)",
                    )
                    .bind(new_id())
                    .bind(user_id)
                    .bind(id)
                    .bind(source)
                    .bind(sha256_hex(source))
                    .bind(now)
                    .execute(&mut *tx)
                    .await
                    .map_err(ApiError::internal)?;
                    imported += 1;
                }
                tx.commit().await.map_err(ApiError::internal)?;
            }
            Ok(_) => {
                tracing::warn!("oc_scripts is not an array; nothing imported");
            }
            Err(error) => {
                tracing::warn!(%error, "oc_scripts is not valid json; nothing imported");
            }
        }
    }
    sqlx::query("INSERT OR REPLACE INTO meta (key, value) VALUES (?, 'done')")
        .bind(&marker)
        .execute(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    Ok(imported)
}

/// Startup hook: import every user's legacy `oc_scripts` once.
pub async fn import_legacy(state: &AppState) -> Result<usize, ApiError> {
    let users: Vec<(i64,)> = sqlx::query_as("SELECT id FROM users ORDER BY id")
        .fetch_all(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    let mut imported = 0;
    for (user_id,) in users {
        imported += ensure_imported(state, user_id).await?;
    }
    Ok(imported)
}

pub async fn list_for(state: &AppState, user_id: i64) -> Result<Value, ApiError> {
    ensure_imported(state, user_id).await?;
    let rows: Vec<(String, String, String, Option<i64>, i64, Option<i64>, i64)> = sqlx::query_as(
        "SELECT s.id, s.name, s.kind, s.applied_version, s.created_at, \
         (SELECT MAX(v.number) FROM script_versions v \
          WHERE v.script_id = s.id AND v.user_id = s.user_id), \
         (SELECT COUNT(*) FROM script_versions v \
          WHERE v.script_id = s.id AND v.user_id = s.user_id) \
         FROM scripts s WHERE s.user_id = ? ORDER BY s.created_at, s.id",
    )
    .bind(user_id)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    Ok(json!(rows
        .into_iter()
        .map(
            |(id, name, kind, applied_version, created_at, latest_version, version_count)| json!({
                "id": id,
                "name": name,
                "kind": kind,
                "appliedVersion": applied_version,
                "createdAt": created_at,
                "latestVersion": latest_version,
                "versionCount": version_count,
            })
        )
        .collect::<Vec<_>>()))
}

pub async fn get_for(state: &AppState, user_id: i64, id: &str) -> Result<Value, ApiError> {
    ensure_imported(state, user_id).await?;
    detail_for(state, user_id, id).await
}

pub async fn create_for(
    state: &AppState,
    actor: &Actor,
    name: &str,
    kind: Option<&str>,
    source: &str,
    message: Option<&str>,
) -> Result<Value, ApiError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(bad("`name` is required"));
    }
    let kind = kind
        .map(str::trim)
        .filter(|kind| !kind.is_empty())
        .unwrap_or("indicator");
    if kind.len() > 32 {
        return Err(bad("`kind` is too long"));
    }
    let cap = crate::liveness::script_max_bytes(state).await;
    if source.len() > cap {
        return Err(too_large(source.len(), cap));
    }
    ensure_imported(state, actor.user_id).await?;
    let now = now_seconds();
    let id = new_id();
    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;
    sqlx::query(
        "INSERT INTO scripts (id, user_id, name, kind, applied_version, created_at) \
         VALUES (?, ?, ?, ?, 1, ?)",
    )
    .bind(&id)
    .bind(actor.user_id)
    .bind(name)
    .bind(kind)
    .bind(now)
    .execute(&mut *tx)
    .await
    .map_err(ApiError::internal)?;
    sqlx::query(
        "INSERT INTO script_versions (id, user_id, script_id, number, source, message, author, \
         parent, sha256, label, created_at) VALUES (?, ?, ?, 1, ?, ?, ?, NULL, ?, NULL, ?)",
    )
    .bind(new_id())
    .bind(actor.user_id)
    .bind(&id)
    .bind(source)
    .bind(message.unwrap_or_default())
    .bind(&actor.author)
    .bind(sha256_hex(source))
    .bind(now)
    .execute(&mut *tx)
    .await
    .map_err(ApiError::internal)?;
    tx.commit().await.map_err(ApiError::internal)?;
    detail_for(state, actor.user_id, &id).await
}

pub struct Mutation {
    pub body: Value,
    pub conflict: bool,
}

fn conflict_body(latest: &VersionRow, parent: Option<i64>) -> Value {
    json!({
        "error": {
            "code": "stale_version",
            "message": match parent {
                Some(parent) => format!(
                    "the save is based on version {parent}, but version {} is current",
                    latest.number
                ),
                None => format!("version {} is current", latest.number),
            },
        },
        "currentVersion": latest.number,
        "version": version_json(latest),
    })
}

fn unchanged(latest: &VersionRow) -> Mutation {
    Mutation {
        body: json!({ "created": false, "version": version_json(latest) }),
        conflict: false,
    }
}

async fn prune(
    tx: &mut Transaction<'_, Sqlite>,
    user_id: i64,
    script_id: &str,
    applied_version: Option<i64>,
    limit: usize,
) -> Result<(), ApiError> {
    let rows: Vec<(i64, Option<String>)> = sqlx::query_as(
        "SELECT number, label FROM script_versions \
         WHERE script_id = ? AND user_id = ? ORDER BY number DESC",
    )
    .bind(script_id)
    .bind(user_id)
    .fetch_all(&mut **tx)
    .await
    .map_err(ApiError::internal)?;
    let mut kept = HashSet::new();
    let mut drop_numbers = Vec::new();
    for (index, (number, label)) in rows.iter().enumerate() {
        let named = label
            .as_deref()
            .is_some_and(|label| !label.trim().is_empty());
        let applied = applied_version == Some(*number);
        if index < limit || named || applied {
            kept.insert(*number);
        } else {
            drop_numbers.push(*number);
        }
    }
    for number in drop_numbers {
        sqlx::query(
            "DELETE FROM script_versions WHERE script_id = ? AND user_id = ? AND number = ?",
        )
        .bind(script_id)
        .bind(user_id)
        .bind(number)
        .execute(&mut **tx)
        .await
        .map_err(ApiError::internal)?;
    }
    Ok(())
}

pub async fn save_version_for(
    state: &AppState,
    actor: &Actor,
    script_id: &str,
    source: &str,
    message: Option<&str>,
    parent: Option<i64>,
) -> Result<Mutation, ApiError> {
    let cap = crate::liveness::script_max_bytes(state).await;
    if source.len() > cap {
        return Err(too_large(source.len(), cap));
    }
    let max_versions = crate::liveness::script_max_versions(state).await;
    ensure_imported(state, actor.user_id).await?;
    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;
    let script: Option<(Option<i64>,)> =
        sqlx::query_as("SELECT applied_version FROM scripts WHERE id = ? AND user_id = ?")
            .bind(script_id)
            .bind(actor.user_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(ApiError::internal)?;
    let Some((applied_version,)) = script else {
        return Err(not_found(script_id));
    };
    let latest = {
        let row: Option<(
            String,
            i64,
            String,
            String,
            String,
            Option<i64>,
            String,
            Option<String>,
            i64,
        )> = sqlx::query_as(
            "SELECT id, number, source, message, author, parent, sha256, label, created_at \
             FROM script_versions WHERE script_id = ? AND user_id = ? \
             ORDER BY number DESC LIMIT 1",
        )
        .bind(script_id)
        .bind(actor.user_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(ApiError::internal)?;
        let Some(row) = row else {
            return Err(ApiError::internal("a script has no versions"));
        };
        version_of(row)
    };
    if let Some(parent) = parent {
        if parent != latest.number {
            return Ok(Mutation {
                body: conflict_body(&latest, Some(parent)),
                conflict: true,
            });
        }
    }
    if latest.source == source {
        return Ok(unchanged(&latest));
    }
    let now = now_seconds();
    let number = latest.number + 1;
    let sha256 = sha256_hex(source);
    let version = VersionRow {
        id: new_id(),
        number,
        source: source.to_owned(),
        message: message.unwrap_or_default().to_owned(),
        author: actor.author.clone(),
        parent: Some(latest.number),
        sha256: sha256.clone(),
        label: None,
        created_at: now,
    };
    sqlx::query(
        "INSERT INTO script_versions (id, user_id, script_id, number, source, message, author, \
         parent, sha256, label, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, NULL, ?)",
    )
    .bind(&version.id)
    .bind(actor.user_id)
    .bind(script_id)
    .bind(number)
    .bind(source)
    .bind(&version.message)
    .bind(&version.author)
    .bind(latest.number)
    .bind(&sha256)
    .bind(now)
    .execute(&mut *tx)
    .await
    .map_err(ApiError::internal)?;
    prune(
        &mut tx,
        actor.user_id,
        script_id,
        applied_version,
        max_versions.max(1),
    )
    .await?;
    tx.commit().await.map_err(ApiError::internal)?;
    Ok(Mutation {
        body: json!({ "created": true, "version": version_json(&version) }),
        conflict: false,
    })
}

pub async fn restore_for(
    state: &AppState,
    actor: &Actor,
    script_id: &str,
    number: i64,
    message: Option<&str>,
    parent: Option<i64>,
) -> Result<Mutation, ApiError> {
    let max_versions = crate::liveness::script_max_versions(state).await;
    ensure_imported(state, actor.user_id).await?;
    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;
    let script: Option<(Option<i64>,)> =
        sqlx::query_as("SELECT applied_version FROM scripts WHERE id = ? AND user_id = ?")
            .bind(script_id)
            .bind(actor.user_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(ApiError::internal)?;
    let Some((applied_version,)) = script else {
        return Err(not_found(script_id));
    };
    let latest_row: Option<(
        String,
        i64,
        String,
        String,
        String,
        Option<i64>,
        String,
        Option<String>,
        i64,
    )> = sqlx::query_as(
        "SELECT id, number, source, message, author, parent, sha256, label, created_at \
         FROM script_versions WHERE script_id = ? AND user_id = ? \
         ORDER BY number DESC LIMIT 1",
    )
    .bind(script_id)
    .bind(actor.user_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(ApiError::internal)?;
    let Some(latest_row) = latest_row else {
        return Err(ApiError::internal("a script has no versions"));
    };
    let latest = version_of(latest_row);
    if let Some(parent) = parent {
        if parent != latest.number {
            return Ok(Mutation {
                body: conflict_body(&latest, Some(parent)),
                conflict: true,
            });
        }
    }
    let target = {
        let row: Option<(
            String,
            i64,
            String,
            String,
            String,
            Option<i64>,
            String,
            Option<String>,
            i64,
        )> = sqlx::query_as(
            "SELECT id, number, source, message, author, parent, sha256, label, created_at \
             FROM script_versions WHERE script_id = ? AND user_id = ? AND number = ?",
        )
        .bind(script_id)
        .bind(actor.user_id)
        .bind(number)
        .fetch_optional(&mut *tx)
        .await
        .map_err(ApiError::internal)?;
        let Some(row) = row else {
            return Err(ApiError::new(
                StatusCode::NOT_FOUND,
                "not_found",
                format!("no version {number}"),
            ));
        };
        version_of(row)
    };
    if target.source == latest.source {
        return Ok(unchanged(&latest));
    }
    let now = now_seconds();
    let new_number = latest.number + 1;
    let message = message
        .map(str::to_owned)
        .filter(|message| !message.trim().is_empty())
        .unwrap_or_else(|| format!("restore version {number}"));
    let version = VersionRow {
        id: new_id(),
        number: new_number,
        source: target.source.clone(),
        message,
        author: actor.author.clone(),
        parent: Some(latest.number),
        sha256: target.sha256.clone(),
        label: None,
        created_at: now,
    };
    sqlx::query(
        "INSERT INTO script_versions (id, user_id, script_id, number, source, message, author, \
         parent, sha256, label, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, NULL, ?)",
    )
    .bind(&version.id)
    .bind(actor.user_id)
    .bind(script_id)
    .bind(new_number)
    .bind(&version.source)
    .bind(&version.message)
    .bind(&version.author)
    .bind(latest.number)
    .bind(&version.sha256)
    .bind(now)
    .execute(&mut *tx)
    .await
    .map_err(ApiError::internal)?;
    prune(
        &mut tx,
        actor.user_id,
        script_id,
        applied_version,
        max_versions.max(1),
    )
    .await?;
    tx.commit().await.map_err(ApiError::internal)?;
    Ok(Mutation {
        body: json!({ "created": true, "version": version_json(&version) }),
        conflict: false,
    })
}

pub async fn patch_for(
    state: &AppState,
    user_id: i64,
    script_id: &str,
    name: Option<&str>,
    applied_version: Option<i64>,
) -> Result<Value, ApiError> {
    ensure_imported(state, user_id).await?;
    let script = script_row(&state.pool, user_id, script_id)
        .await?
        .ok_or_else(|| not_found(script_id))?;
    if let Some(name) = name {
        let name = name.trim();
        if name.is_empty() {
            return Err(bad("`name` cannot be empty"));
        }
        sqlx::query("UPDATE scripts SET name = ? WHERE id = ? AND user_id = ?")
            .bind(name)
            .bind(script_id)
            .bind(user_id)
            .execute(&state.pool)
            .await
            .map_err(ApiError::internal)?;
    }
    if let Some(applied) = applied_version {
        let exists: Option<(i64,)> = sqlx::query_as(
            "SELECT number FROM script_versions \
             WHERE script_id = ? AND user_id = ? AND number = ?",
        )
        .bind(script_id)
        .bind(user_id)
        .bind(applied)
        .fetch_optional(&state.pool)
        .await
        .map_err(ApiError::internal)?;
        if exists.is_none() {
            return Err(bad(format!("no version {applied}")));
        }
        sqlx::query("UPDATE scripts SET applied_version = ? WHERE id = ? AND user_id = ?")
            .bind(applied)
            .bind(script_id)
            .bind(user_id)
            .execute(&state.pool)
            .await
            .map_err(ApiError::internal)?;
    }
    let _ = script;
    detail_for(state, user_id, script_id).await
}

pub async fn label_for(
    state: &AppState,
    user_id: i64,
    script_id: &str,
    number: i64,
    label: Option<&str>,
) -> Result<Value, ApiError> {
    ensure_imported(state, user_id).await?;
    if script_row(&state.pool, user_id, script_id).await?.is_none() {
        return Err(not_found(script_id));
    }
    let label = label.map(str::trim).filter(|label| !label.is_empty());
    let result = sqlx::query(
        "UPDATE script_versions SET label = ? \
         WHERE script_id = ? AND user_id = ? AND number = ?",
    )
    .bind(label)
    .bind(script_id)
    .bind(user_id)
    .bind(number)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    if result.rows_affected() == 0 {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            format!("no version {number}"),
        ));
    }
    let rows: Vec<(
        String,
        i64,
        String,
        String,
        String,
        Option<i64>,
        String,
        Option<String>,
        i64,
    )> = sqlx::query_as(
        "SELECT id, number, source, message, author, parent, sha256, label, created_at \
         FROM script_versions WHERE script_id = ? AND user_id = ? AND number = ?",
    )
    .bind(script_id)
    .bind(user_id)
    .bind(number)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    let version = rows
        .into_iter()
        .next()
        .map(version_of)
        .ok_or_else(|| ApiError::internal("the labelled version vanished"))?;
    Ok(version_json(&version))
}

pub async fn delete_for(
    state: &AppState,
    user_id: i64,
    script_id: &str,
) -> Result<Value, ApiError> {
    ensure_imported(state, user_id).await?;
    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;
    let result = sqlx::query("DELETE FROM scripts WHERE id = ? AND user_id = ?")
        .bind(script_id)
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(ApiError::internal)?;
    if result.rows_affected() == 0 {
        return Err(not_found(script_id));
    }
    sqlx::query("DELETE FROM script_versions WHERE script_id = ? AND user_id = ?")
        .bind(script_id)
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(ApiError::internal)?;
    tx.commit().await.map_err(ApiError::internal)?;
    Ok(json!({ "ok": true }))
}

// ---- HTTP handlers ----

#[derive(Deserialize)]
pub struct CreateBody {
    pub name: String,
    #[serde(default)]
    pub kind: Option<String>,
    pub source: String,
    #[serde(default)]
    pub message: Option<String>,
}

pub async fn list(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
) -> Result<Json<Value>, ApiError> {
    let actor = actor(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    Ok(Json(list_for(&state, actor.user_id).await?))
}

pub async fn get(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let actor = actor(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    Ok(Json(get_for(&state, actor.user_id, &id).await?))
}

pub async fn create(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Json(body): Json<CreateBody>,
) -> Result<Json<Value>, ApiError> {
    let actor = actor(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    Ok(Json(
        create_for(
            &state,
            &actor,
            &body.name,
            body.kind.as_deref(),
            &body.source,
            body.message.as_deref(),
        )
        .await?,
    ))
}

#[derive(Deserialize)]
pub struct SaveBody {
    pub source: String,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(
        default,
        alias = "parentVersion",
        alias = "baseVersion",
        alias = "base_version",
        alias = "fromVersion",
        alias = "version"
    )]
    pub parent: Option<i64>,
}

pub async fn save_version(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Path(id): Path<String>,
    Json(body): Json<SaveBody>,
) -> Result<Response, ApiError> {
    let actor = actor(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let outcome = save_version_for(
        &state,
        &actor,
        &id,
        &body.source,
        body.message.as_deref(),
        body.parent,
    )
    .await?;
    Ok(if outcome.conflict {
        (StatusCode::CONFLICT, Json(outcome.body)).into_response()
    } else {
        Json(outcome.body).into_response()
    })
}

#[derive(Deserialize)]
pub struct RestoreBody {
    pub number: i64,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(
        default,
        alias = "parentVersion",
        alias = "baseVersion",
        alias = "base_version",
        alias = "fromVersion",
        alias = "version"
    )]
    pub parent: Option<i64>,
}

pub async fn restore(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Path(id): Path<String>,
    Json(body): Json<RestoreBody>,
) -> Result<Response, ApiError> {
    let actor = actor(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let outcome = restore_for(
        &state,
        &actor,
        &id,
        body.number,
        body.message.as_deref(),
        body.parent,
    )
    .await?;
    Ok(if outcome.conflict {
        (StatusCode::CONFLICT, Json(outcome.body)).into_response()
    } else {
        Json(outcome.body).into_response()
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchBody {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default, alias = "applied_version")]
    pub applied_version: Option<i64>,
}

pub async fn patch(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Path(id): Path<String>,
    Json(body): Json<PatchBody>,
) -> Result<Json<Value>, ApiError> {
    let actor = actor(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    Ok(Json(
        patch_for(
            &state,
            actor.user_id,
            &id,
            body.name.as_deref(),
            body.applied_version,
        )
        .await?,
    ))
}

#[derive(Deserialize)]
pub struct LabelBody {
    #[serde(default)]
    pub label: Option<String>,
}

pub async fn label_version(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Path((id, number)): Path<(String, i64)>,
    Json(body): Json<LabelBody>,
) -> Result<Json<Value>, ApiError> {
    let actor = actor(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    Ok(Json(
        label_for(&state, actor.user_id, &id, number, body.label.as_deref()).await?,
    ))
}

pub async fn delete(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let actor = actor(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    Ok(Json(delete_for(&state, actor.user_id, &id).await?))
}

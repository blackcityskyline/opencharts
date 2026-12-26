//! Scripts with versions (docs/ROADMAP.md → 73.1).
//!
//! One model for saved indicator scripts: a script row plus numbered,
//! immutable source versions. A save names the version it was made from, so a
//! stale save answers 409 with the current version and never overwrites
//! (like settings, 37). Text identical to the latest version creates no
//! version. Every query is filtered by `user_id` (69.x), and the old
//! `oc_scripts` kv entry is imported once as version 1 of each script.

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Extension, Json,
};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use sqlx::{Sqlite, SqliteConnection, Transaction};

use crate::{
    archive::{self, CandleQuery},
    auth::{ApiError, AuthInfo},
    now_seconds, AppState,
};

/// The browser runtime bundled for the server sandbox (73.6).
const INDICATOR_HOST: &str = include_str!("../../../assets/indicator-host.js");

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

#[derive(sqlx::FromRow)]
struct ScriptRow {
    id: String,
    name: String,
    kind: String,
    applied_version: Option<i64>,
    created_at: i64,
}

#[derive(sqlx::FromRow)]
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

const VERSION_COLUMNS: &str =
    "id, number, source, message, author, parent, sha256, label, created_at";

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
    sqlx::query_as::<_, ScriptRow>(
        "SELECT id, name, kind, applied_version, created_at \
         FROM scripts WHERE id = ? AND user_id = ?",
    )
    .bind(id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
    .map_err(ApiError::internal)
}

async fn versions_of(
    conn: &mut SqliteConnection,
    user_id: i64,
    script_id: &str,
) -> Result<Vec<VersionRow>, ApiError> {
    sqlx::query_as::<_, VersionRow>(&format!(
        "SELECT {VERSION_COLUMNS} FROM script_versions \
         WHERE script_id = ? AND user_id = ? ORDER BY number"
    ))
    .bind(script_id)
    .bind(user_id)
    .fetch_all(&mut *conn)
    .await
    .map_err(ApiError::internal)
}

async fn latest_version(
    conn: &mut SqliteConnection,
    user_id: i64,
    script_id: &str,
) -> Result<Option<VersionRow>, ApiError> {
    sqlx::query_as::<_, VersionRow>(&format!(
        "SELECT {VERSION_COLUMNS} FROM script_versions \
         WHERE script_id = ? AND user_id = ? ORDER BY number DESC LIMIT 1"
    ))
    .bind(script_id)
    .bind(user_id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(ApiError::internal)
}

async fn version_by_number(
    conn: &mut SqliteConnection,
    user_id: i64,
    script_id: &str,
    number: i64,
) -> Result<Option<VersionRow>, ApiError> {
    sqlx::query_as::<_, VersionRow>(&format!(
        "SELECT {VERSION_COLUMNS} FROM script_versions \
         WHERE script_id = ? AND user_id = ? AND number = ?"
    ))
    .bind(script_id)
    .bind(user_id)
    .bind(number)
    .fetch_optional(&mut *conn)
    .await
    .map_err(ApiError::internal)
}

async fn insert_version(
    tx: &mut Transaction<'_, Sqlite>,
    user_id: i64,
    script_id: &str,
    version: &VersionRow,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO script_versions (id, user_id, script_id, number, source, message, author, \
         parent, sha256, label, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&version.id)
    .bind(user_id)
    .bind(script_id)
    .bind(version.number)
    .bind(&version.source)
    .bind(&version.message)
    .bind(&version.author)
    .bind(version.parent)
    .bind(&version.sha256)
    .bind(&version.label)
    .bind(version.created_at)
    .execute(&mut **tx)
    .await
    .map_err(ApiError::internal)?;
    Ok(())
}

async fn detail_for(state: &AppState, user_id: i64, id: &str) -> Result<Value, ApiError> {
    let script = script_row(&state.pool, user_id, id)
        .await?
        .ok_or_else(|| not_found(id))?;
    let mut conn = state.pool.acquire().await.map_err(ApiError::internal)?;
    let versions = versions_of(&mut conn, user_id, id).await?;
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
    let cap = crate::liveness::script_max_bytes(state).await;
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
                    if source.len() > cap {
                        tracing::warn!(
                            id,
                            bytes = source.len(),
                            cap,
                            "legacy oc_scripts source is over the cap; skipped"
                        );
                        continue;
                    }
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
                    let version = VersionRow {
                        id: new_id(),
                        number: 1,
                        source: source.to_owned(),
                        message: "imported from oc_scripts".to_owned(),
                        author: "import".to_owned(),
                        parent: None,
                        sha256: sha256_hex(source),
                        label: None,
                        created_at: now,
                    };
                    insert_version(&mut tx, user_id, id, &version).await?;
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
    type ScriptListRow = (String, String, String, Option<i64>, i64, Option<i64>, i64);
    let rows: Vec<ScriptListRow> = sqlx::query_as(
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
    // An agent's script is a draft until the owner applies it; the owner's own
    // new script starts applied as before.
    let applied_version: Option<i64> = if actor.author.starts_with("agent:") {
        None
    } else {
        Some(1)
    };
    sqlx::query(
        "INSERT INTO scripts (id, user_id, name, kind, applied_version, created_at) \
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(actor.user_id)
    .bind(name)
    .bind(kind)
    .bind(applied_version)
    .bind(now)
    .execute(&mut *tx)
    .await
    .map_err(ApiError::internal)?;
    let version = VersionRow {
        id: new_id(),
        number: 1,
        source: source.to_owned(),
        message: message.unwrap_or_default().to_owned(),
        author: actor.author.clone(),
        parent: None,
        sha256: sha256_hex(source),
        label: None,
        created_at: now,
    };
    insert_version(&mut tx, actor.user_id, &id, &version).await?;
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
    let mut drop_numbers = Vec::new();
    for (index, (number, label)) in rows.iter().enumerate() {
        let named = label
            .as_deref()
            .is_some_and(|label| !label.trim().is_empty());
        let applied = applied_version == Some(*number);
        if index >= limit && !named && !applied {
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
    parent: i64,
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
    let latest = latest_version(&mut tx, actor.user_id, script_id)
        .await?
        .ok_or_else(|| ApiError::internal("a script has no versions"))?;
    if parent != latest.number {
        return Ok(Mutation {
            body: conflict_body(&latest, Some(parent)),
            conflict: true,
        });
    }
    if latest.source == source {
        return Ok(unchanged(&latest));
    }
    let now = now_seconds();
    let version = VersionRow {
        id: new_id(),
        number: latest.number + 1,
        source: source.to_owned(),
        message: message.unwrap_or_default().to_owned(),
        author: actor.author.clone(),
        parent: Some(latest.number),
        sha256: sha256_hex(source),
        label: None,
        created_at: now,
    };
    insert_version(&mut tx, actor.user_id, script_id, &version).await?;
    if !actor.author.starts_with("agent:") {
        prune(
            &mut tx,
            actor.user_id,
            script_id,
            applied_version,
            max_versions.max(1),
        )
        .await?;
    }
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
    let cap = crate::liveness::script_max_bytes(state).await;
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
    let latest = latest_version(&mut tx, actor.user_id, script_id)
        .await?
        .ok_or_else(|| ApiError::internal("a script has no versions"))?;
    if let Some(parent) = parent {
        if parent != latest.number {
            return Ok(Mutation {
                body: conflict_body(&latest, Some(parent)),
                conflict: true,
            });
        }
    }
    let target = version_by_number(&mut tx, actor.user_id, script_id, number)
        .await?
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::NOT_FOUND,
                "not_found",
                format!("no version {number}"),
            )
        })?;
    if target.source.len() > cap {
        return Err(too_large(target.source.len(), cap));
    }
    if target.source == latest.source {
        return Ok(unchanged(&latest));
    }
    let now = now_seconds();
    let message = message
        .map(str::to_owned)
        .filter(|message| !message.trim().is_empty())
        .unwrap_or_else(|| format!("restore version {number}"));
    let version = VersionRow {
        id: new_id(),
        number: latest.number + 1,
        source: target.source,
        message,
        author: actor.author.clone(),
        parent: Some(latest.number),
        sha256: target.sha256,
        label: None,
        created_at: now,
    };
    insert_version(&mut tx, actor.user_id, script_id, &version).await?;
    if !actor.author.starts_with("agent:") {
        prune(
            &mut tx,
            actor.user_id,
            script_id,
            applied_version,
            max_versions.max(1),
        )
        .await?;
    }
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
    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;
    let exists: Option<(i64,)> =
        sqlx::query_as("SELECT 1 FROM scripts WHERE id = ? AND user_id = ?")
            .bind(script_id)
            .bind(user_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(ApiError::internal)?;
    if exists.is_none() {
        return Err(not_found(script_id));
    }
    let name = match name {
        Some(name) => {
            let name = name.trim();
            if name.is_empty() {
                return Err(bad("`name` cannot be empty"));
            }
            Some(name)
        }
        None => None,
    };
    if let Some(applied) = applied_version {
        if version_by_number(&mut tx, user_id, script_id, applied)
            .await?
            .is_none()
        {
            return Err(bad(format!("no version {applied}")));
        }
    }
    if let Some(name) = name {
        sqlx::query("UPDATE scripts SET name = ? WHERE id = ? AND user_id = ?")
            .bind(name)
            .bind(script_id)
            .bind(user_id)
            .execute(&mut *tx)
            .await
            .map_err(ApiError::internal)?;
    }
    if let Some(applied) = applied_version {
        sqlx::query("UPDATE scripts SET applied_version = ? WHERE id = ? AND user_id = ?")
            .bind(applied)
            .bind(script_id)
            .bind(user_id)
            .execute(&mut *tx)
            .await
            .map_err(ApiError::internal)?;
    }
    tx.commit().await.map_err(ApiError::internal)?;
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
    let mut conn = state.pool.acquire().await.map_err(ApiError::internal)?;
    let version = version_by_number(&mut conn, user_id, script_id, number)
        .await?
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

pub async fn latest_number(
    state: &AppState,
    user_id: i64,
    script_id: &str,
) -> Result<Option<i64>, ApiError> {
    let mut conn = state.pool.acquire().await.map_err(ApiError::internal)?;
    Ok(latest_version(&mut conn, user_id, script_id)
        .await?
        .map(|version| version.number))
}

fn diff_lines(before: &str, after: &str) -> Value {
    let left: Vec<&str> = before.lines().collect();
    let right: Vec<&str> = after.lines().collect();
    let mut prefix = 0;
    while prefix < left.len() && prefix < right.len() && left[prefix] == right[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < left.len().saturating_sub(prefix)
        && suffix < right.len().saturating_sub(prefix)
        && left[left.len() - 1 - suffix] == right[right.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let left_end = left.len() - suffix;
    let right_end = right.len() - suffix;
    let mut lines = Vec::new();
    for (index, line) in left.iter().enumerate().take(left_end).skip(prefix) {
        lines.push(json!({ "op": "remove", "line": index + 1, "text": line }));
    }
    for (index, line) in right.iter().enumerate().take(right_end).skip(prefix) {
        lines.push(json!({ "op": "add", "line": index + 1, "text": line }));
    }
    let removed = left_end.saturating_sub(prefix);
    let added = right_end.saturating_sub(prefix);
    json!({
        "lines": lines,
        "removed": removed,
        "added": added,
        "unchanged": removed == 0 && added == 0,
    })
}

/// The diff between the currently applied version and one version of a script.
pub async fn diff_for(
    state: &AppState,
    user_id: i64,
    script_id: &str,
    from_version: Option<i64>,
    to_version: i64,
) -> Result<Value, ApiError> {
    ensure_imported(state, user_id).await?;
    let script = script_row(&state.pool, user_id, script_id)
        .await?
        .ok_or_else(|| not_found(script_id))?;
    let mut conn = state.pool.acquire().await.map_err(ApiError::internal)?;
    let target = version_by_number(&mut conn, user_id, script_id, to_version)
        .await?
        .ok_or_else(|| bad(format!("no version {to_version}")))?;
    let from_number = from_version.or(script.applied_version);
    let source = match from_number {
        Some(number) => Some(
            version_by_number(&mut conn, user_id, script_id, number)
                .await?
                .ok_or_else(|| bad(format!("no version {number}")))?,
        ),
        None => None,
    };
    let before = source
        .as_ref()
        .map(|version| version.source.as_str())
        .unwrap_or("");
    Ok(json!({
        "scriptId": script_id,
        "fromVersion": source.as_ref().map(|version| version.number),
        "toVersion": target.number,
        "fromAuthor": source.as_ref().map(|version| version.author.clone()),
        "toAuthor": target.author,
        "fromSha256": source.as_ref().map(|version| version.sha256.clone()),
        "toSha256": target.sha256,
        "diff": diff_lines(before, &target.source),
    }))
}

/// An agent's apply request: writes a pending row and never moves the pointer.
pub async fn request_apply_for(
    state: &AppState,
    actor: &Actor,
    script_id: &str,
    version: Option<i64>,
) -> Result<Value, ApiError> {
    ensure_imported(state, actor.user_id).await?;
    let script = script_row(&state.pool, actor.user_id, script_id)
        .await?
        .ok_or_else(|| not_found(script_id))?;
    let target = match version {
        Some(version) => version,
        None => latest_number(state, actor.user_id, script_id)
            .await?
            .ok_or_else(|| bad("the script has no versions"))?,
    };
    let diff = diff_for(state, actor.user_id, script_id, None, target).await?;
    let id = new_id();
    let now = now_seconds();
    sqlx::query(
        "INSERT INTO script_apply_requests \
         (id, user_id, script_id, version, requested_by, state, created_at) \
         VALUES (?, ?, ?, ?, ?, 'pending', ?)",
    )
    .bind(&id)
    .bind(actor.user_id)
    .bind(script_id)
    .bind(target)
    .bind(&actor.author)
    .bind(now)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    Ok(json!({
        "status": "pending_owner_confirmation",
        "requestId": id,
        "id": script_id,
        "version": target,
        "appliedVersion": script.applied_version,
        "origin": actor.author,
        "diff": diff["diff"],
    }))
}

pub async fn list_apply_requests(state: &AppState, user_id: i64) -> Result<Value, ApiError> {
    ensure_imported(state, user_id).await?;
    let rows: Vec<(String, String, String, i64, String, i64)> = sqlx::query_as(
        "SELECT r.id, r.script_id, s.name, r.version, r.requested_by, r.created_at \
         FROM script_apply_requests r \
         JOIN scripts s ON s.id = r.script_id AND s.user_id = r.user_id \
         WHERE r.user_id = ? AND r.state = 'pending' \
         ORDER BY r.created_at, r.id",
    )
    .bind(user_id)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    let mut requests = Vec::with_capacity(rows.len());
    for (id, script_id, name, version, origin, created_at) in rows {
        let diff = diff_for(state, user_id, &script_id, None, version).await?;
        requests.push(json!({
            "id": id,
            "scriptId": script_id,
            "scriptName": name,
            "version": version,
            "origin": origin,
            "createdAt": created_at,
            "diff": diff["diff"],
            "fromVersion": diff["fromVersion"],
        }));
    }
    Ok(json!({ "requests": requests }))
}

/// The owner confirms a pending request: this is the only path from an agent
/// save to the applied pointer besides the owner's direct apply route.
pub async fn confirm_apply_request(
    state: &AppState,
    user_id: i64,
    request_id: &str,
    actor: &str,
) -> Result<Value, ApiError> {
    ensure_imported(state, user_id).await?;
    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;
    let row: Option<(String, i64)> = sqlx::query_as(
        "SELECT script_id, version FROM script_apply_requests \
         WHERE id = ? AND user_id = ? AND state = 'pending'",
    )
    .bind(request_id)
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(ApiError::internal)?;
    let Some((script_id, version)) = row else {
        let exists: Option<(String,)> =
            sqlx::query_as("SELECT state FROM script_apply_requests WHERE id = ? AND user_id = ?")
                .bind(request_id)
                .bind(user_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(ApiError::internal)?;
        return Err(if exists.is_some() {
            ApiError::new(
                StatusCode::CONFLICT,
                "not_pending",
                "the apply request is no longer pending",
            )
        } else {
            ApiError::new(StatusCode::NOT_FOUND, "not_found", "no such apply request")
        });
    };
    if version_by_number(&mut tx, user_id, &script_id, version)
        .await?
        .is_none()
    {
        return Err(bad(format!("no version {version}")));
    }
    let claimed = sqlx::query(
        "UPDATE script_apply_requests SET state = 'confirmed', resolved_at = ? \
         WHERE id = ? AND user_id = ? AND state = 'pending'",
    )
    .bind(now_seconds())
    .bind(request_id)
    .bind(user_id)
    .execute(&mut *tx)
    .await
    .map_err(ApiError::internal)?;
    if claimed.rows_affected() == 0 {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "not_pending",
            "the apply request is no longer pending",
        ));
    }
    sqlx::query("UPDATE scripts SET applied_version = ? WHERE id = ? AND user_id = ?")
        .bind(version)
        .bind(&script_id)
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(ApiError::internal)?;
    tx.commit().await.map_err(ApiError::internal)?;
    if let Err(error) = crate::audit::record_for(
        &state.pool,
        Some(user_id),
        actor,
        "script.apply",
        None,
        json!({ "requestId": request_id, "scriptId": script_id, "version": version }),
        "ok",
    )
    .await
    {
        tracing::warn!("audit write failed for script.apply: {error}");
    }
    let outcome = detail_for(state, user_id, &script_id).await?;
    Ok(json!({
        "id": request_id,
        "scriptId": script_id,
        "version": version,
        "appliedVersion": outcome["appliedVersion"],
        "script": outcome,
    }))
}

pub async fn reject_apply_request(
    state: &AppState,
    user_id: i64,
    request_id: &str,
    actor: &str,
) -> Result<Value, ApiError> {
    let changed = sqlx::query(
        "UPDATE script_apply_requests SET state = 'rejected', resolved_at = ? \
         WHERE id = ? AND user_id = ? AND state = 'pending'",
    )
    .bind(now_seconds())
    .bind(request_id)
    .bind(user_id)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    if changed.rows_affected() == 0 {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            "no pending apply request",
        ));
    }
    if let Err(error) = crate::audit::record_for(
        &state.pool,
        Some(user_id),
        actor,
        "script.apply.reject",
        None,
        json!({ "requestId": request_id }),
        "ok",
    )
    .await
    {
        tracing::warn!("audit write failed for script.apply.reject: {error}");
    }
    Ok(json!({ "id": request_id, "state": "rejected" }))
}

pub async fn apply_for_owner(
    state: &AppState,
    user_id: i64,
    script_id: &str,
    version: i64,
    actor: &str,
) -> Result<Value, ApiError> {
    let detail = patch_for(state, user_id, script_id, None, Some(version)).await?;
    if let Err(error) = crate::audit::record_for(
        &state.pool,
        Some(user_id),
        actor,
        "script.apply",
        None,
        json!({ "scriptId": script_id, "version": version }),
        "ok",
    )
    .await
    {
        tracing::warn!("audit write failed for script.apply: {error}");
    }
    Ok(detail)
}

fn normalize_interval(value: &str) -> Option<(&'static str, &'static str)> {
    match value.trim().to_ascii_lowercase().as_str() {
        "1m" | "m1" => Some(("1m", "M1")),
        "5m" | "m5" => Some(("5m", "M5")),
        "15m" | "m15" => Some(("15m", "M15")),
        "30m" | "m30" => Some(("30m", "M30")),
        "1h" | "h1" => Some(("1h", "H1")),
        "4h" | "h4" => Some(("4h", "H4")),
        "1d" | "d1" => Some(("1d", "D1")),
        _ => None,
    }
}

fn summarize_plots(raw: Option<&Value>) -> Value {
    let Some(plots) = raw.and_then(Value::as_object) else {
        return json!({});
    };
    let mut out = Map::new();
    for (key, points) in plots {
        let Some(list) = points.as_array() else {
            continue;
        };
        let last = list.last();
        out.insert(
            key.clone(),
            json!({
                "points": list.len(),
                "last": last.and_then(|point| point.get("value")).cloned().unwrap_or(Value::Null),
                "time": last.and_then(|point| point.get("time")).cloned().unwrap_or(Value::Null),
            }),
        );
    }
    Value::Object(out)
}

fn evaluate_indicator_host(
    source: String,
    candles_json: String,
    options_json: String,
) -> Result<String, String> {
    use rquickjs::{CatchResultExt, Context, Function, Runtime};

    let runtime = Runtime::new().map_err(|error| error.to_string())?;
    runtime.set_memory_limit(64 * 1024 * 1024);
    let started_at = std::time::Instant::now();
    let deadline = started_at + std::time::Duration::from_secs(3);
    runtime.set_interrupt_handler(Some(Box::new(move || std::time::Instant::now() > deadline)));
    let context = Context::full(&runtime).map_err(|error| error.to_string())?;
    context.with(|ctx| {
        ctx.eval::<(), _>(INDICATOR_HOST)
            .catch(&ctx)
            .map_err(|error| format!("{error:?}"))?;
        let host: rquickjs::Object = ctx
            .globals()
            .get("__indicatorHost")
            .map_err(|error| format!("{error:?}"))?;
        let run: Function = host.get("run").map_err(|error| format!("{error:?}"))?;
        match run
            .call::<_, String>((source, candles_json, options_json))
            .catch(&ctx)
        {
            Ok(output) => Ok(output),
            Err(error) => {
                if started_at.elapsed() >= std::time::Duration::from_secs(2) {
                    Ok(json!({
                        "error": { "kind": "limit", "message": "script exceeded its time budget" }
                    })
                    .to_string())
                } else {
                    Err(format!("{error:?}"))
                }
            }
        }
    })
}

fn evaluate_host_text(method: &str, source: String) -> Result<String, String> {
    use rquickjs::{CatchResultExt, Context, Function, Runtime};

    let runtime = Runtime::new().map_err(|error| error.to_string())?;
    runtime.set_memory_limit(64 * 1024 * 1024);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    runtime.set_interrupt_handler(Some(Box::new(move || std::time::Instant::now() > deadline)));
    let context = Context::full(&runtime).map_err(|error| error.to_string())?;
    context.with(|ctx| {
        ctx.eval::<(), _>(INDICATOR_HOST)
            .catch(&ctx)
            .map_err(|error| format!("{error:?}"))?;
        let host: rquickjs::Object = ctx
            .globals()
            .get("__indicatorHost")
            .map_err(|error| format!("{error:?}"))?;
        let call: Function = host.get(method).map_err(|error| format!("{error:?}"))?;
        call.call::<_, String>((source,))
            .catch(&ctx)
            .map_err(|error| format!("{error:?}"))
    })
}

fn evaluate_check_host(source: String) -> Result<String, String> {
    evaluate_host_text("check", source)
}

/// Type diagnostics for script source; a read-only check, never part of a run.
pub async fn check_source(state: &AppState, source: &str) -> Result<Value, ApiError> {
    let cap = crate::liveness::script_max_bytes(state).await;
    if source.trim().is_empty() {
        return Err(bad("`source` is required"));
    }
    if source.len() > cap {
        return Err(too_large(source.len(), cap));
    }
    let source = source.to_owned();
    let raw = match tokio::time::timeout(
        std::time::Duration::from_secs(4),
        tokio::task::spawn_blocking(move || evaluate_check_host(source)),
    )
    .await
    {
        Ok(joined) => joined
            .map_err(ApiError::internal)?
            .map_err(ApiError::internal)?,
        Err(_) => {
            return Err(ApiError::new(
                StatusCode::REQUEST_TIMEOUT,
                "timeout",
                "script check exceeded its time budget",
            ))
        }
    };
    let diagnostics: Value = serde_json::from_str(&raw).map_err(ApiError::internal)?;
    let ok = diagnostics.as_array().is_none_or(Vec::is_empty);
    Ok(json!({ "ok": ok, "diagnostics": diagnostics }))
}

/// Runs an indicator source only in the QuickJS sandbox over archive candles.
pub async fn test_source(
    state: &AppState,
    source: &str,
    symbol: &str,
    interval: &str,
    from: i64,
    to: i64,
    inputs: &Value,
) -> Result<Value, ApiError> {
    let cap = crate::liveness::script_max_bytes(state).await;
    if source.trim().is_empty() {
        return Err(bad("`source` is required"));
    }
    if source.len() > cap {
        return Err(too_large(source.len(), cap));
    }
    let (runtime_tf, archive_tf) =
        normalize_interval(interval).ok_or_else(|| bad("unknown interval"))?;
    let Json(mut bars) = archive::candles(
        State(state.clone()),
        Query(CandleQuery {
            symbol: symbol.to_owned(),
            from,
            to,
            tf: archive_tf.to_owned(),
        }),
    )
    .await?;
    let truncated = bars.len() > 5000;
    if truncated {
        let start = bars.len() - 5000;
        bars = bars[start..].to_vec();
    }
    let normalized = symbol.trim().to_ascii_uppercase();
    let (source_id, archive_symbol) = archive::split_id(&normalized);
    let tick_size = archive::Archive::new(state.reader().clone())
        .tick_size(source_id, archive_symbol)
        .await
        .ok()
        .and_then(|value| value.parse::<f64>().ok())
        .unwrap_or(0.0);
    let options = json!({
        "symbol": symbol,
        "timeframe": runtime_tf,
        "tickSize": tick_size,
        "inputs": inputs.as_object().cloned().unwrap_or_default(),
    });
    let candles_json = serde_json::to_string(&bars).map_err(ApiError::internal)?;
    let options_json = options.to_string();
    let source = source.to_owned();
    let raw = match tokio::time::timeout(
        std::time::Duration::from_secs(4),
        tokio::task::spawn_blocking(move || {
            evaluate_indicator_host(source, candles_json, options_json)
        }),
    )
    .await
    {
        Ok(joined) => joined
            .map_err(ApiError::internal)?
            .map_err(ApiError::internal)?,
        Err(_) => json!({
            "error": { "kind": "limit", "message": "script exceeded its time budget" }
        })
        .to_string(),
    };
    let host: Value = serde_json::from_str(&raw).map_err(ApiError::internal)?;
    let result = host.get("result").cloned().unwrap_or(Value::Null);
    let error = result
        .get("error")
        .cloned()
        .filter(|value| !value.is_null())
        .or_else(|| host.get("error").cloned());
    let ok = error.is_none() && result.get("ok").and_then(Value::as_bool).unwrap_or(false);
    let alerts = result
        .get("alerts")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let alerts_count = alerts.len();
    Ok(json!({
        "ok": ok,
        "symbol": symbol,
        "interval": runtime_tf,
        "bars": bars.len(),
        "truncated": truncated,
        "plots": summarize_plots(result.get("plots")),
        "plotDeclarations": result.get("plotDeclarations").cloned().unwrap_or(json!({})),
        "inputDeclarations": result.get("inputDeclarations").cloned().unwrap_or(json!({})),
        "alerts": { "count": alerts_count, "events": alerts.into_iter().take(20).collect::<Vec<_>>() },
        "markers": result.get("markers").and_then(Value::as_array).map(Vec::len).unwrap_or(0),
        "drawings": {
            "boxes": result.get("boxes").and_then(Value::as_array).map(Vec::len).unwrap_or(0),
            "lines": result.get("lines").and_then(Value::as_array).map(Vec::len).unwrap_or(0),
            "labels": result.get("labels").and_then(Value::as_array).map(Vec::len).unwrap_or(0),
        },
        "logs": result.get("logs").cloned().unwrap_or(json!([])),
        "warnings": result.get("warnings").cloned().unwrap_or(json!([])),
        "error": error,
    }))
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
    let parent = body.parent.ok_or_else(|| bad("`parent` is required"))?;
    let outcome = save_version_for(
        &state,
        &actor,
        &id,
        &body.source,
        body.message.as_deref(),
        parent,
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
    let auth = auth.as_ref().map(|Extension(info)| info);
    if body.applied_version.is_some() && auth.and_then(AuthInfo::token_id).is_some() {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "session_required",
            "only the owner's session may apply a script version",
        ));
    }
    let actor = actor(&state, auth).await?;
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyBody {
    #[serde(default, alias = "applied_version")]
    pub version: Option<i64>,
}

pub async fn apply(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Path(id): Path<String>,
    Json(body): Json<ApplyBody>,
) -> Result<Json<Value>, ApiError> {
    let auth = auth.as_ref().map(|Extension(info)| info);
    let actor = actor(&state, auth).await?;
    let version = body.version.ok_or_else(|| bad("`version` is required"))?;
    Ok(Json(
        apply_for_owner(
            &state,
            actor.user_id,
            &id,
            version,
            &crate::audit::actor(auth),
        )
        .await?,
    ))
}

pub async fn apply_requests(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
) -> Result<Json<Value>, ApiError> {
    let actor = actor(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    Ok(Json(list_apply_requests(&state, actor.user_id).await?))
}

pub async fn confirm_apply_request_route(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let auth = auth.as_ref().map(|Extension(info)| info);
    let actor = actor(&state, auth).await?;
    Ok(Json(
        confirm_apply_request(&state, actor.user_id, &id, &crate::audit::actor(auth)).await?,
    ))
}

pub async fn reject_apply_request_route(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let auth = auth.as_ref().map(|Extension(info)| info);
    let actor = actor(&state, auth).await?;
    Ok(Json(
        reject_apply_request(&state, actor.user_id, &id, &crate::audit::actor(auth)).await?,
    ))
}

#[derive(Deserialize)]
pub struct DiffQuery {
    #[serde(default)]
    pub from: Option<i64>,
    pub to: i64,
}

pub async fn diff(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Path(id): Path<String>,
    Query(query): Query<DiffQuery>,
) -> Result<Json<Value>, ApiError> {
    let actor = actor(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    Ok(Json(
        diff_for(&state, actor.user_id, &id, query.from, query.to).await?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quickjs_strip_matches_the_browser_golden_fixtures() {
        for fixture in [
            include_str!("../../../../src/sdk/__golden__/ts-strip/enums.json"),
            include_str!("../../../../src/sdk/__golden__/ts-strip/generics.json"),
            include_str!("../../../../src/sdk/__golden__/ts-strip/satisfies.json"),
            include_str!("../../../../src/sdk/__golden__/ts-strip/plain-js.json"),
        ] {
            let value: Value = serde_json::from_str(fixture).expect("fixture");
            let source = value["source"].as_str().expect("source").to_owned();
            let expected = value["output"].as_str().expect("output");
            let actual = evaluate_host_text("strip", source).expect("strip in QuickJS");
            assert_eq!(&actual, expected, "fixture bytes differ");
        }
    }
}

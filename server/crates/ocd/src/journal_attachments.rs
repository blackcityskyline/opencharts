//! Journal attachments (docs/ROADMAP.md → 42.6).
//!
//! The file name is the server's own random id, never a client string. Type is
//! decided by the first bytes, not by the content type. Files live under
//! `OCD_DATA_DIR/attachments/yyyy/mm/` and go away with their row.

use std::path::PathBuf;

use axum::{
    body::{to_bytes, Bytes},
    extract::{FromRequest, Multipart, Path, Query, Request, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{audit, auth::ApiError, now_seconds, AppState};

/// 10 MB per file, as the step says.
const MAX_BYTES: usize = 10 * 1024 * 1024;

fn bad(message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "bad_request", message)
}

fn not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "not_found", "no such attachment")
}

/// Magic bytes only: a text file renamed `.png` is not a PNG.
fn kind_of(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    if bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some(("image/png", "png"));
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(("image/jpeg", "jpg"));
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(("image/webp", "webp"));
    }
    None
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadQuery {
    pub tf: Option<String>,
    pub taken_at: Option<i64>,
    #[serde(default)]
    pub caption: Option<String>,
    /// `auto` for a capture, `upload` for a person's file.
    #[serde(default)]
    pub kind: Option<String>,
}

/// Pull the file out of a multipart body, or take the whole body as the file.
async fn body_bytes(request: Request) -> Result<Bytes, ApiError> {
    let multipart = request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("multipart/form-data"));
    if !multipart {
        return to_bytes(request.into_body(), MAX_BYTES + 1)
            .await
            .map_err(|_| bad("the body is larger than 10 MB"));
    }
    let mut multipart = Multipart::from_request(request, &())
        .await
        .map_err(|error| bad(error.to_string()))?;
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|error| bad(error.to_string()))?
    {
        if field.file_name().is_some() || field.name() == Some("file") {
            return field.bytes().await.map_err(|error| bad(error.to_string()));
        }
    }
    Err(bad("the multipart body has no file part"))
}

async fn attachment_dir(state: &AppState, taken_at: i64) -> PathBuf {
    let at = chrono::DateTime::<chrono::Utc>::from_timestamp(taken_at, 0)
        .unwrap_or_else(chrono::Utc::now);
    state
        .data_dir()
        .join("attachments")
        .join(at.format("%Y").to_string())
        .join(at.format("%m").to_string())
}

async fn total_bytes(state: &AppState) -> Result<i64, ApiError> {
    sqlx::query_scalar("SELECT COALESCE(SUM(bytes), 0) FROM attachments")
        .fetch_one(&state.pool)
        .await
        .map_err(ApiError::internal)
}

/// Delete the oldest unpinned files of trades that are not starred until the
/// stored bytes are under `OCD_SHOTS_MAX_GB`. Returns how many went.
async fn evict(state: &AppState, mut bytes: i64) -> Result<usize, ApiError> {
    let limit = (state.shots_max_gb() * 1024.0 * 1024.0 * 1024.0) as i64;
    let mut removed = 0;
    while bytes > limit {
        let row: Option<(String, String, i64)> = sqlx::query_as(
            "SELECT a.id, a.path, a.bytes FROM attachments a \
             JOIN trades t ON t.id = a.trade_id \
             WHERE a.pinned = 0 AND t.starred = 0 \
             ORDER BY a.taken_at, a.id LIMIT 1",
        )
        .fetch_optional(&state.pool)
        .await
        .map_err(ApiError::internal)?;
        let Some((id, path, size)) = row else {
            break;
        };
        sqlx::query("DELETE FROM attachments WHERE id = ?")
            .bind(&id)
            .execute(&state.pool)
            .await
            .map_err(ApiError::internal)?;
        let full = state.data_dir().join(&path);
        if let Err(error) = std::fs::remove_file(&full) {
            tracing::warn!(path = %full.display(), %error, "attachment file removal");
        }
        bytes -= size;
        removed += 1;
    }
    if removed > 0 {
        let detail = json!({ "removed": removed, "bytes": bytes, "limitBytes": limit });
        if let Err(error) = audit::record(
            &state.pool,
            "system",
            "journal.attachments.evict",
            None,
            detail,
            "ok",
        )
        .await
        {
            tracing::warn!(%error, "audit write failed for attachment eviction");
        }
    }
    Ok(removed)
}

/// `POST /api/journal/trades/:id/attachments`.
pub async fn upload(
    State(state): State<AppState>,
    Path(trade): Path<String>,
    Query(query): Query<UploadQuery>,
    request: Request,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let exists: Option<String> = sqlx::query_scalar("SELECT id FROM trades WHERE id = ?")
        .bind(&trade)
        .fetch_optional(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    if exists.is_none() {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            "no such trade",
        ));
    }
    let bytes = body_bytes(request).await?;
    if bytes.is_empty() {
        return Err(bad("the file is empty"));
    }
    if bytes.len() > MAX_BYTES {
        return Err(bad("the file is larger than 10 MB"));
    }
    let Some((mime, extension)) = kind_of(&bytes) else {
        return Err(bad("only png, jpeg and webp are accepted"));
    };
    let kind = match query.kind.as_deref() {
        None | Some("upload") => "upload",
        Some("auto") => "auto",
        Some(_) => return Err(bad("kind must be `auto` or `upload`")),
    };
    let taken_at = query.taken_at.unwrap_or_else(now_seconds);
    let id: String = sqlx::query_scalar("SELECT lower(hex(randomblob(16)))")
        .fetch_one(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    let dir = attachment_dir(&state, taken_at).await;
    std::fs::create_dir_all(&dir).map_err(ApiError::internal)?;
    let relative = format!(
        "attachments/{}/{}/{}.{extension}",
        chrono::DateTime::<chrono::Utc>::from_timestamp(taken_at, 0)
            .unwrap_or_else(chrono::Utc::now)
            .format("%Y"),
        chrono::DateTime::<chrono::Utc>::from_timestamp(taken_at, 0)
            .unwrap_or_else(chrono::Utc::now)
            .format("%m"),
        id,
    );
    std::fs::write(state.data_dir().join(&relative), &bytes).map_err(ApiError::internal)?;

    let pinned = 0_i64;
    sqlx::query(
        "INSERT INTO attachments (id, trade_id, kind, path, tf, taken_at, mime, bytes, caption, \
         pinned) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&trade)
    .bind(kind)
    .bind(&relative)
    .bind(&query.tf)
    .bind(taken_at)
    .bind(mime)
    .bind(bytes.len() as i64)
    .bind(&query.caption)
    .bind(pinned)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    let total = total_bytes(&state).await?;
    evict(&state, total).await?;

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "id": id,
            "kind": kind,
            "tf": query.tf,
            "takenAt": taken_at,
            "mime": mime,
            "bytes": bytes.len(),
            "caption": query.caption,
            "pinned": false,
            "url": format!("/api/journal/attachments/{id}"),
        })),
    ))
}

/// `GET /api/journal/attachments/:id`: the bytes, after the session check.
pub async fn download(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let row: Option<(String, String)> =
        sqlx::query_as("SELECT path, mime FROM attachments WHERE id = ?")
            .bind(&id)
            .fetch_optional(&state.pool)
            .await
            .map_err(ApiError::internal)?;
    let Some((relative, mime)) = row else {
        return Err(not_found());
    };
    // The path is server-generated; refuse anything that still looks like a
    // traversal instead of trusting the row.
    if relative.contains("..") {
        return Err(ApiError::internal("attachment path is not safe"));
    }
    let bytes = std::fs::read(state.data_dir().join(&relative)).map_err(|error| {
        tracing::error!(%error, path = %relative, "attachment file");
        ApiError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            "the attachment file is missing",
        )
    })?;
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(&mime).map_err(ApiError::internal)?,
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=3600"),
    );
    Ok((headers, bytes).into_response())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchAttachment {
    #[serde(default)]
    pub caption: Option<String>,
    #[serde(default)]
    pub pinned: Option<bool>,
}

/// `PATCH /api/journal/attachments/:id`: caption and pin only.
pub async fn patch(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<PatchAttachment>,
) -> Result<Json<Value>, ApiError> {
    let exists: Option<String> = sqlx::query_scalar("SELECT id FROM attachments WHERE id = ?")
        .bind(&id)
        .fetch_optional(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    if exists.is_none() {
        return Err(not_found());
    }
    if let Some(caption) = &body.caption {
        let caption = caption.trim();
        sqlx::query("UPDATE attachments SET caption = ? WHERE id = ?")
            .bind((!caption.is_empty()).then_some(caption))
            .bind(&id)
            .execute(&state.pool)
            .await
            .map_err(ApiError::internal)?;
    }
    if let Some(pinned) = body.pinned {
        sqlx::query("UPDATE attachments SET pinned = ? WHERE id = ?")
            .bind(i64::from(pinned))
            .bind(&id)
            .execute(&state.pool)
            .await
            .map_err(ApiError::internal)?;
    }
    Ok(Json(json!({ "updated": true })))
}

/// `DELETE /api/journal/attachments/:id`: the row and the file.
pub async fn delete(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let row: Option<(String,)> = sqlx::query_as("SELECT path FROM attachments WHERE id = ?")
        .bind(&id)
        .fetch_optional(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    let Some((relative,)) = row else {
        return Err(not_found());
    };
    sqlx::query("DELETE FROM attachments WHERE id = ?")
        .bind(&id)
        .execute(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    if let Err(error) = std::fs::remove_file(state.data_dir().join(&relative)) {
        tracing::warn!(%error, path = %relative, "attachment file removal");
    }
    Ok(Json(json!({ "deleted": true })))
}

/// `GET /api/journal/storage`.
pub async fn storage(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let (count, bytes): (i64, i64) =
        sqlx::query_as("SELECT COUNT(*), COALESCE(SUM(bytes), 0) FROM attachments")
            .fetch_one(&state.pool)
            .await
            .map_err(ApiError::internal)?;
    let limit_bytes = (state.shots_max_gb() * 1024.0 * 1024.0 * 1024.0) as i64;
    Ok(Json(json!({
        "count": count,
        "bytes": bytes,
        "limitBytes": limit_bytes,
        "limitGb": state.shots_max_gb(),
    })))
}

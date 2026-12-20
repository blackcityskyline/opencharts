//! Journal attachments (docs/ROADMAP.md → 42.6).
//!
//! The file name is the server's own random id, never a client string. Type is
//! decided by the first bytes, not by the content type. Files live under
//! `OCD_DATA_DIR/attachments/yyyy/mm/` and go away with their row.

use std::path::{Component, Path as FsPath, PathBuf};

use axum::{
    body::{to_bytes, Bytes},
    extract::{FromRequest, Multipart, Path, Query, Request, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Extension, Json,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{audit, auth::ApiError, now_seconds, AppState};

/// 10 MB per file, as the step says.
const MAX_BYTES: usize = 10 * 1024 * 1024;

fn bad(message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "bad_request", message)
}

async fn handler_user(
    state: &AppState,
    auth: Option<&crate::auth::AuthInfo>,
) -> Result<i64, ApiError> {
    crate::auth::acting_user(state, auth).await
}

fn not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "not_found", "no such attachment")
}

/// Resolve a stored relative path strictly under the data directory.
pub(crate) fn safe_attachment_path(
    data_dir: &std::path::Path,
    relative: &str,
) -> Result<PathBuf, ApiError> {
    let path = FsPath::new(relative);
    if path.is_absolute() {
        return Err(ApiError::internal("attachment path is not safe"));
    }
    let mut clean = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => clean.push(part),
            _ => return Err(ApiError::internal("attachment path is not safe")),
        }
    }
    if clean.as_os_str().is_empty() {
        return Err(ApiError::internal("attachment path is not safe"));
    }
    Ok(data_dir.join(clean))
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
    /// `full` (a finished capture) or `preview`; uploads are full.
    #[serde(default)]
    pub fidelity: Option<String>,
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
            let mut field = field;
            let mut bytes = Vec::new();
            while let Some(chunk) = field
                .chunk()
                .await
                .map_err(|error| bad(error.to_string()))?
            {
                if bytes.len() + chunk.len() > MAX_BYTES {
                    return Err(bad("the file is larger than 10 MB"));
                }
                bytes.extend_from_slice(&chunk);
            }
            return Ok(Bytes::from(bytes));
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

async fn total_bytes(state: &AppState, user_id: i64) -> Result<i64, ApiError> {
    sqlx::query_scalar("SELECT COALESCE(SUM(bytes), 0) FROM attachments WHERE user_id = ?")
        .bind(user_id)
        .fetch_one(&state.pool)
        .await
        .map_err(ApiError::internal)
}

/// Delete the acting user's oldest unpinned files of trades that are not
/// starred until his stored bytes are under `OCD_SHOTS_MAX_GB` (69.11: the
/// budget is one user's, so an upload never evicts another user's file).
/// Returns how many went.
async fn evict(state: &AppState, user_id: i64, mut bytes: i64) -> Result<usize, ApiError> {
    let limit = (state.shots_max_gb() * 1024.0 * 1024.0 * 1024.0) as i64;
    let mut removed = 0;
    while bytes > limit {
        let row: Option<(String, String, i64)> = sqlx::query_as(
            "SELECT a.id, a.path, a.bytes FROM attachments a \
             JOIN trades t ON t.id = a.trade_id \
             WHERE a.user_id = ? AND a.pinned = 0 AND t.starred = 0 \
             ORDER BY a.taken_at, a.id LIMIT 1",
        )
        .bind(user_id)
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
        let full = match safe_attachment_path(&state.data_dir(), &path) {
            Ok(full) => full,
            Err(_) => {
                tracing::warn!(%path, "refusing to remove an unsafe attachment path");
                bytes -= size;
                removed += 1;
                continue;
            }
        };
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

/// What a 42.9 capture adds to an upload: the request it settles and the
/// timeframe/event time the server already knows. `None` for a plain upload.
#[derive(Default)]
struct Capture<'a> {
    id: Option<&'a str>,
    tf: Option<&'a str>,
    taken_at: Option<i64>,
}

/// Everything after the bytes are in hand: validate, write the file, insert
/// the row. `capture_id` is set when the file belongs to a 42.9 request, which
/// makes it shared by every trade linked to that request.
async fn save_attachment(
    state: &AppState,
    trade_id: &str,
    capture: &Capture<'_>,
    query: &UploadQuery,
    bytes: &[u8],
) -> Result<Value, ApiError> {
    if bytes.is_empty() {
        return Err(bad("the file is empty"));
    }
    if bytes.len() > MAX_BYTES {
        return Err(bad("the file is larger than 10 MB"));
    }
    let Some((mime, extension)) = kind_of(bytes) else {
        return Err(bad("only png, jpeg and webp are accepted"));
    };
    let kind = match (query.kind.as_deref(), capture.id.is_some()) {
        (_, true) => "auto",
        (None | Some("upload"), false) => "upload",
        (Some("auto"), false) => "auto",
        (Some(_), false) => return Err(bad("kind must be `auto` or `upload`")),
    };
    let fidelity = match query.fidelity.as_deref() {
        None | Some("full") => "full",
        Some("preview") => "preview",
        Some(_) => return Err(bad("fidelity must be `full` or `preview`")),
    };
    // The client need not repeat the capture's own timeframe and time, and a
    // stale value would be worse than the server's.
    let tf = capture.tf.or(query.tf.as_deref());
    let taken_at = capture
        .taken_at
        .or(query.taken_at)
        .unwrap_or_else(now_seconds);
    // The file belongs to the trade's user: that is whose budget it counts
    // against (69.11). A trade without an owner cannot hold one, so check
    // before writing anything to disk.
    let user_id: Option<i64> = sqlx::query_scalar("SELECT user_id FROM trades WHERE id = ?")
        .bind(trade_id)
        .fetch_optional(&state.pool)
        .await
        .map_err(ApiError::internal)?
        .flatten();
    let Some(user_id) = user_id else {
        return Err(ApiError::internal("the trade has no owner"));
    };
    let id: String = sqlx::query_scalar("SELECT lower(hex(randomblob(16)))")
        .fetch_one(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    let dir = attachment_dir(state, taken_at).await;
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
    let full = safe_attachment_path(&state.data_dir(), &relative)?;
    std::fs::write(&full, bytes).map_err(ApiError::internal)?;
    let inserted = sqlx::query(
        "INSERT INTO attachments (id, trade_id, kind, path, tf, taken_at, mime, bytes, caption, \
         pinned, capture_id, fidelity, user_id) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 0, ?, ?, ?)",
    )
    .bind(&id)
    .bind(trade_id)
    .bind(kind)
    .bind(&relative)
    .bind(tf)
    .bind(taken_at)
    .bind(mime)
    .bind(bytes.len() as i64)
    .bind(&query.caption)
    .bind(capture.id)
    .bind(fidelity)
    .bind(user_id)
    .execute(&state.pool)
    .await;
    if let Err(error) = inserted {
        if let Err(remove) = std::fs::remove_file(&full) {
            tracing::warn!(path = %full.display(), %remove, "orphan attachment cleanup");
        }
        return Err(ApiError::internal(error));
    }

    let total = total_bytes(state, user_id).await?;
    evict(state, user_id, total).await?;

    Ok(json!({
        "id": id,
        "kind": kind,
        "tf": tf,
        "takenAt": taken_at,
        "mime": mime,
        "bytes": bytes.len(),
        "caption": query.caption,
        "pinned": false,
        "fidelity": fidelity,
        "url": format!("/api/journal/attachments/{id}"),
    }))
}

/// `POST /api/journal/trades/:id/attachments`.
pub async fn upload(
    State(state): State<AppState>,
    auth: Option<Extension<crate::auth::AuthInfo>>,
    Path(trade): Path<String>,
    Query(query): Query<UploadQuery>,
    request: Request,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let exists: Option<String> =
        sqlx::query_scalar("SELECT id FROM trades WHERE id = ? AND user_id = ?")
            .bind(&trade)
            .bind(user_id)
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
    let saved = save_attachment(&state, &trade, &Capture::default(), &query, &bytes).await?;
    state.resource_changed(crate::mcp_resources::trade_uri(&trade));
    Ok((StatusCode::CREATED, Json(saved)))
}

/// `POST /api/journal/captures/:id`: the client's rendered PNG (42.9). One
/// file serves every trade linked to the request; the first is the owner.
pub async fn upload_capture(
    State(state): State<AppState>,
    auth: Option<Extension<crate::auth::AuthInfo>>,
    Path(id): Path<String>,
    Query(query): Query<UploadQuery>,
    request: Request,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let row: Option<(String, String, String, i64)> = sqlx::query_as(
        "SELECT c.status, COALESCE(t.trade_id, ''), c.tf, c.event_at \
         FROM capture_requests c \
         LEFT JOIN trade_captures t ON t.request_id = c.id \
         WHERE c.id = ? AND c.user_id = ? LIMIT 1",
    )
    .bind(&id)
    .bind(user_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    let Some((status, trade, tf, event_at)) = row else {
        return Err(not_found());
    };
    if trade.is_empty() {
        return Err(not_found());
    }
    if status == "done" || status == "failed" || status == "expired" {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "conflict",
            "this capture is already settled",
        ));
    }
    let bytes = body_bytes(request).await?;
    let saved = save_attachment(
        &state,
        &trade,
        &Capture {
            id: Some(&id),
            tf: Some(&tf),
            taken_at: Some(event_at),
        },
        &query,
        &bytes,
    )
    .await?;
    let attachment = saved["id"].as_str().unwrap_or_default().to_owned();
    sqlx::query(
        "UPDATE capture_requests SET status = 'done', attachment_id = ? \
         WHERE id = ? AND user_id = ?",
    )
    .bind(&attachment)
    .bind(&id)
    .bind(user_id)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    state.resource_changed(crate::mcp_resources::trade_uri(&trade));
    Ok((StatusCode::CREATED, Json(saved)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FailBody {
    pub reason: String,
}

/// `POST /api/journal/captures/:id/fail`: retry twice, then `failed`.
pub async fn fail_capture(
    State(state): State<AppState>,
    auth: Option<Extension<crate::auth::AuthInfo>>,
    Path(id): Path<String>,
    Json(body): Json<FailBody>,
) -> Result<Json<Value>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let reason = body.reason.trim();
    if reason.is_empty() {
        return Err(bad("a failure needs a reason"));
    }
    let service = crate::captures::CaptureService::new(state.pool.clone(), state.captures());
    let (status, attempts) = service
        .fail(&id, Some(user_id), reason)
        .await
        .map_err(|error| {
            if error == "no such capture" {
                not_found()
            } else {
                ApiError::internal(error)
            }
        })?;
    Ok(Json(json!({ "status": status, "attempts": attempts })))
}

/// `GET /api/journal/attachments/:id`: the bytes, after the session check.
pub async fn download(
    State(state): State<AppState>,
    auth: Option<Extension<crate::auth::AuthInfo>>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let row: Option<(String, String)> =
        sqlx::query_as("SELECT path, mime FROM attachments WHERE id = ? AND user_id = ?")
            .bind(&id)
            .bind(user_id)
            .fetch_optional(&state.pool)
            .await
            .map_err(ApiError::internal)?;
    let Some((relative, mime)) = row else {
        return Err(not_found());
    };
    // The path is server-generated; refuse anything that still escapes the
    // data directory instead of trusting the row.
    let full = safe_attachment_path(&state.data_dir(), &relative)?;
    let bytes = std::fs::read(full).map_err(|error| {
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
    auth: Option<Extension<crate::auth::AuthInfo>>,
    Path(id): Path<String>,
    Json(body): Json<PatchAttachment>,
) -> Result<Json<Value>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let trade: Option<String> =
        sqlx::query_scalar("SELECT trade_id FROM attachments WHERE id = ? AND user_id = ?")
            .bind(&id)
            .bind(user_id)
            .fetch_optional(&state.pool)
            .await
            .map_err(ApiError::internal)?;
    let Some(trade) = trade else {
        return Err(not_found());
    };
    if let Some(caption) = &body.caption {
        let caption = caption.trim();
        sqlx::query("UPDATE attachments SET caption = ? WHERE id = ? AND user_id = ?")
            .bind((!caption.is_empty()).then_some(caption))
            .bind(&id)
            .bind(user_id)
            .execute(&state.pool)
            .await
            .map_err(ApiError::internal)?;
    }
    if let Some(pinned) = body.pinned {
        sqlx::query("UPDATE attachments SET pinned = ? WHERE id = ? AND user_id = ?")
            .bind(i64::from(pinned))
            .bind(&id)
            .bind(user_id)
            .execute(&state.pool)
            .await
            .map_err(ApiError::internal)?;
    }
    state.resource_changed(crate::mcp_resources::trade_uri(&trade));
    Ok(Json(json!({ "updated": true })))
}

/// `DELETE /api/journal/attachments/:id`: the row and the file.
pub async fn delete(
    State(state): State<AppState>,
    auth: Option<Extension<crate::auth::AuthInfo>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let row: Option<(String, Option<String>)> =
        sqlx::query_as("SELECT path, trade_id FROM attachments WHERE id = ? AND user_id = ?")
            .bind(&id)
            .bind(user_id)
            .fetch_optional(&state.pool)
            .await
            .map_err(ApiError::internal)?;
    let Some((relative, trade)) = row else {
        return Err(not_found());
    };
    sqlx::query("DELETE FROM attachments WHERE id = ? AND user_id = ?")
        .bind(&id)
        .bind(user_id)
        .execute(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    match safe_attachment_path(&state.data_dir(), &relative) {
        Ok(full) => {
            if let Err(error) = std::fs::remove_file(full) {
                tracing::warn!(%error, path = %relative, "attachment file removal");
            }
        }
        Err(_) => tracing::warn!(path = %relative, "refusing to remove an unsafe attachment path"),
    }
    if let Some(trade) = trade {
        state.resource_changed(crate::mcp_resources::trade_uri(&trade));
    }
    Ok(Json(json!({ "deleted": true })))
}

/// `GET /api/journal/storage`: one user's files, not the box's (69.11).
pub async fn storage(
    State(state): State<AppState>,
    auth: Option<Extension<crate::auth::AuthInfo>>,
) -> Result<Json<Value>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let (count, bytes): (i64, i64) = sqlx::query_as(
        "SELECT COUNT(*), COALESCE(SUM(bytes), 0) FROM attachments WHERE user_id = ?",
    )
    .bind(user_id)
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

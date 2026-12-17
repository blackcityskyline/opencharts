//! Synced settings documents (docs/design/ACCOUNTS.md, ROADMAP 69.4).
//!
//! One JSON document per namespace per user, versioned by `rev`: a write
//! carries the `baseRev` it read, and a stale one is refused with 409
//! `stale_rev` plus the current document, so the client merges per key
//! instead of overwriting blindly (69.5). Deletes tombstone the row, so a
//! rev never rolls back into a later writer's hands. Namespaces are
//! `^[a-z][a-z0-9_-]*$`, at most 32 characters; a document is at most 256 KiB
//! serialized — anything bigger belongs in kv or a file, not in a document
//! every tab downloads on start.

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Extension, Json,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    auth::{acting_user, ApiError, AuthInfo},
    AppState, ServerEvent,
};

/// The serialized size cap for one document (design test 6).
pub const MAX_DOC_BYTES: usize = 256 * 1024;
/// The longest namespace name.
pub const MAX_NS_LEN: usize = 32;

/// The field names a settings document may never carry (design test 6): a
/// secret belongs in the encrypted store, never in a document every tab
/// downloads. Exact names, not substrings — a `keymap` of hotkey bindings is
/// data, not a credential, while `apiToken` is refused on sight.
const SECRET_KEYS: [&str; 11] = [
    "password",
    "pin",
    "token",
    "secret",
    "key",
    "apikey",
    "apitoken",
    "accesstoken",
    "refreshtoken",
    "privatekey",
    "secretkey",
];

fn has_secret_field(value: &Value) -> bool {
    match value {
        Value::Object(map) => map.iter().any(|(key, nested)| {
            SECRET_KEYS.contains(&key.to_ascii_lowercase().as_str()) || has_secret_field(nested)
        }),
        Value::Array(items) => items.iter().any(has_secret_field),
        _ => false,
    }
}

/// 69.8: tell this user's other devices that `ns` moved. The event carries the
/// rev only; a device fetches the document, so a large one is not fan-out.
fn announce(state: &AppState, user_id: i64, ns: &str, rev: i64) {
    state.announce(ServerEvent::Settings {
        ns: ns.to_owned(),
        rev,
        user_id,
    });
}

fn bad(message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "bad_request", message.into())
}

fn check_ns(ns: &str) -> Result<String, ApiError> {
    let valid = !ns.is_empty()
        && ns.len() <= MAX_NS_LEN
        && ns.starts_with(|c: char| c.is_ascii_lowercase())
        && ns
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-');
    if valid {
        Ok(ns.to_owned())
    } else {
        Err(bad(format!("invalid namespace {ns:?}")))
    }
}

async fn user_of(state: &AppState, auth: Option<&AuthInfo>) -> Result<i64, ApiError> {
    acting_user(state, auth).await
}

fn conflict(ns: &str, rev: i64, doc: Option<Value>) -> Response {
    (
        StatusCode::CONFLICT,
        Json(json!({
            "error": {
                "code": "stale_rev",
                "message": format!("{ns} changed since rev {rev}; merge and retry"),
            },
            "ns": ns,
            "rev": rev,
            "doc": doc,
        })),
    )
        .into_response()
}

/// 70.18: the doc the 409 reports after a first-writer race. The winner row
/// was selected right after the failed insert; if it has vanished since, that
/// is an internal error, never a made-up rev-1 copy of the caller's document.
fn conflict_winner(ns: &str, winner: Option<(i64, String)>) -> Result<Response, ApiError> {
    let Some((rev, winner_doc)) = winner else {
        return Err(ApiError::internal(
            "the conflicting settings row vanished after the insert",
        ));
    };
    let winner_doc: Value = serde_json::from_str(&winner_doc).unwrap_or(Value::Null);
    Ok(conflict(ns, rev, Some(winner_doc)))
}

/// `GET /api/settings`: the caller's namespaces with their revisions.
pub async fn list(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
) -> Result<Json<Value>, ApiError> {
    let user_id = user_of(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT ns, rev FROM settings WHERE user_id = ? AND deleted = 0 ORDER BY ns",
    )
    .bind(user_id)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    Ok(Json(json!(rows
        .into_iter()
        .map(|(ns, rev)| json!({ "ns": ns, "rev": rev }))
        .collect::<Vec<_>>())))
}

fn not_found(ns: &str) -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "not_found",
        format!("no settings namespace {ns:?}"),
    )
}

/// `GET /api/settings/:ns`: the document and its revision.
pub async fn get(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Path(ns): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let user_id = user_of(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let ns = check_ns(&ns)?;
    let row: Option<(i64, String)> = sqlx::query_as(
        "SELECT rev, doc FROM settings WHERE user_id = ? AND ns = ? AND deleted = 0",
    )
    .bind(user_id)
    .bind(&ns)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    let Some((rev, doc)) = row else {
        return Err(not_found(&ns));
    };
    let doc: Value = serde_json::from_str(&doc).unwrap_or(Value::Null);
    Ok(Json(json!({ "ns": ns, "rev": rev, "doc": doc })))
}

#[derive(Deserialize)]
pub struct PutBody {
    pub doc: Value,
    #[serde(default, rename = "baseRev", alias = "base_rev")]
    pub base_rev: Option<i64>,
}

/// `PUT /api/settings/:ns`: write `doc` against `baseRev`.
pub async fn put(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Path(ns): Path<String>,
    Json(body): Json<PutBody>,
) -> Result<Response, ApiError> {
    let user_id = user_of(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let ns = check_ns(&ns)?;
    if has_secret_field(&body.doc) {
        return Err(bad(
            "a settings document must not carry secret fields (password, pin, token, secret, key)",
        ));
    }
    let doc = serde_json::to_string(&body.doc).map_err(ApiError::internal)?;
    if doc.len() > MAX_DOC_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "too_large",
            format!(
                "the document is {} bytes; the cap is {MAX_DOC_BYTES}",
                doc.len()
            ),
        ));
    }
    let now = crate::now_seconds();
    // The conditional write is the lock: the row only moves when its rev is
    // still the one the caller read.
    let new_rev: Option<i64> = sqlx::query_scalar(
        "UPDATE settings SET doc = ?, rev = rev + 1, deleted = 0, updated_at = ? \
         WHERE user_id = ? AND ns = ? AND (? IS NULL OR rev = ?) \
         RETURNING rev",
    )
    .bind(&doc)
    .bind(now)
    .bind(user_id)
    .bind(&ns)
    .bind(body.base_rev)
    .bind(body.base_rev)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    if new_rev.is_none() {
        // Either absent (create it, rev 1) or stale (409 with the truth).
        let current: Option<(i64, String, i64)> =
            sqlx::query_as("SELECT rev, doc, deleted FROM settings WHERE user_id = ? AND ns = ?")
                .bind(user_id)
                .bind(&ns)
                .fetch_optional(&state.pool)
                .await
                .map_err(ApiError::internal)?;
        return match current {
            None => {
                if body.base_rev.is_some() {
                    Ok(conflict(&ns, 0, None))
                } else {
                    // Two first-writers race here: the loser gets DO NOTHING
                    // and answers 409 with the winner's document, never a 500.
                    let inserted = sqlx::query(
                        "INSERT INTO settings (user_id, ns, rev, doc, deleted, updated_at) \
                         VALUES (?, ?, 1, ?, 0, ?) \
                         ON CONFLICT(user_id, ns) DO NOTHING",
                    )
                    .bind(user_id)
                    .bind(&ns)
                    .bind(&doc)
                    .bind(now)
                    .execute(&state.pool)
                    .await
                    .map_err(ApiError::internal)?;
                    if inserted.rows_affected() == 0 {
                        let winner: Option<(i64, String)> = sqlx::query_as(
                            "SELECT rev, doc FROM settings WHERE user_id = ? AND ns = ?",
                        )
                        .bind(user_id)
                        .bind(&ns)
                        .fetch_optional(&state.pool)
                        .await
                        .map_err(ApiError::internal)?;
                        return conflict_winner(&ns, winner);
                    }
                    announce(&state, user_id, &ns, 1);
                    Ok(Json(json!({ "ns": ns, "rev": 1 })).into_response())
                }
            }
            Some((rev, current_doc, deleted)) => {
                let doc = if deleted == 0 {
                    serde_json::from_str(&current_doc).unwrap_or(Value::Null)
                } else {
                    Value::Null
                };
                Ok(conflict(&ns, rev, Some(doc)))
            }
        };
    }
    let rev = new_rev.unwrap();
    announce(&state, user_id, &ns, rev);
    Ok(Json(json!({ "ns": ns, "rev": rev })).into_response())
}

#[derive(Deserialize)]
pub struct DeleteQuery {
    #[serde(default, rename = "baseRev", alias = "base_rev")]
    pub base_rev: Option<i64>,
}

/// `DELETE /api/settings/:ns?baseRev=`: tombstone the namespace.
pub async fn delete(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Path(ns): Path<String>,
    Query(query): Query<DeleteQuery>,
) -> Result<Response, ApiError> {
    let user_id = user_of(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let ns = check_ns(&ns)?;
    let new_rev: Option<i64> = sqlx::query_scalar(
        "UPDATE settings SET doc = '', deleted = 1, rev = rev + 1, updated_at = ? \
         WHERE user_id = ? AND ns = ? AND deleted = 0 AND (? IS NULL OR rev = ?) \
         RETURNING rev",
    )
    .bind(crate::now_seconds())
    .bind(user_id)
    .bind(&ns)
    .bind(query.base_rev)
    .bind(query.base_rev)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    if new_rev.is_none() {
        let current: Option<(i64, String, i64)> =
            sqlx::query_as("SELECT rev, doc, deleted FROM settings WHERE user_id = ? AND ns = ?")
                .bind(user_id)
                .bind(&ns)
                .fetch_optional(&state.pool)
                .await
                .map_err(ApiError::internal)?;
        return match current {
            // Already gone (or never there): a second delete is a 404.
            None => Err(not_found(&ns)),
            Some((rev, current_doc, deleted)) => {
                if deleted != 0 {
                    Err(not_found(&ns))
                } else {
                    let doc = serde_json::from_str(&current_doc).unwrap_or(Value::Null);
                    Ok(conflict(&ns, rev, Some(doc)))
                }
            }
        };
    }
    let rev = new_rev.unwrap();
    announce(&state, user_id, &ns, rev);
    Ok(Json(json!({ "ns": ns, "rev": rev, "deleted": true })).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_conflict_winner_that_vanished_is_an_internal_error() {
        let error = conflict_winner("layout", None).expect_err("must not invent a winner");
        let (code, _, status) = error.parts();
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(code, "internal");
    }

    #[tokio::test]
    async fn a_conflict_winner_is_reported_with_its_revision() {
        let response = conflict_winner("layout", Some((4, "{\"a\":1}".to_owned())))
            .expect("conflict response");
        assert_eq!(response.status(), StatusCode::CONFLICT);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body");
        let body: Value = serde_json::from_slice(&bytes).expect("json");
        assert_eq!(body["rev"], 4, "{body}");
        assert_eq!(body["doc"], json!({ "a": 1 }), "{body}");
    }
}
